"""Audit the paired uniform and nested fields from voxel_interface_accuracy.

    python3 -B tools/bracket_moment.py RUN.csv [MORE.csv ...] > summary.csv

By default each input must contain three 1 ms steps for slope, split and
moment. With --periodic-slab expect eight 2 ms steps for zero-mean, cubic
and cycle in a periodic domain with a fine slab spanning Y and Z.
The summary gives the largest absolute X load differences from the uniform
run, the peaks of each reported velocity norm and the total time spent
stepping each grid. No threshold is applied to the physical differences.
"""

import argparse
import csv
import math
from pathlib import Path
import sys

from pressure_split import geometry as pressure_volumes
from pressure_work import SOLID_M3


RUN = ("backend", "fine_n", "passes", "gx_m_s2")
MODES = ("slope", "split", "moment")
STEPS = (1, 2, 3)
DT_S = .001
SLAB_MODES = ("zero-mean", "cubic", "cycle")
SLAB_STEPS = tuple(range(1, 9))
SLAB_DT_S = .002
LOADS = ("pressure_x_n", "viscous_x_n", "drag_x_n")
REFERENCE = tuple("uniform_" + k for k in LOADS)
WEIGHTS = ("interior_faces", "interior_volume_m3", "interface_faces", "interface_area_m2")
NORMS = ("interior_rms_m_s", "interior_max_m_s", "interface_rms_m_s", "interface_max_m_s")
HEADER = (
    *RUN, "mode", "step", "time_s", "dt_s", *REFERENCE, *LOADS,
    "interior_faces", "interior_volume_m3", "interior_rms_m_s", "interior_max_m_s",
    "interface_faces", "interface_area_m2", "interface_rms_m_s", "interface_max_m_s",
    "uniform_step_s", "nested_step_s",
)
SUMMARY = (
    *RUN, "mode", *("peak_abs_delta_" + k for k in LOADS), *("peak_" + k for k in NORMS),
    "uniform_elapsed_s", "nested_elapsed_s",
)


def geometry(n, *, periodic_slab=False):
    """Count open fine faces and their weights for the centred L bracket."""
    # None of the supported grids aligns with a bracket plane. Starting
    # at the first parent cut cell, pad by n/16 parent cells on each side.
    def extent(low_cm):
        lower = low_cm*(n//2)//100 - n//16
        return n - 4*lower

    xy, z = extent(21), extent(28)
    # A fine periodic seam owns one complete link. Only the two X
    # planes are artificial ends when the block spans Y and Z.
    y, z = (n, n) if periodic_slab else (xy, z)
    ends = 2*y*z if periodic_slab else 2*(xy*xy + 2*xy*z)
    interior = 3*xy*y*z - ends//2

    # In a closed face both tangential intervals must be fully covered.
    # There is one more normal plane than full cells along an arm.
    def full(lo, hi):
        return hi*n//100 - (lo*n+99)//100

    long, short, depth = full(21, 79), full(21, 42), full(28, 72)
    side = depth*(short*(long+1) + (long-short)*(short+1))
    cap = (depth+1)*(2*long*short - short**2)
    faces = interior - 2*side - cap
    # A complete block contributes three volumes minus its exterior
    # halves. Remove solid volume once per axis, then the unused wet
    # halves at blocked interior links, as in the sealed bracket study.
    blocked = math.fsum(b for b, _ in pressure_volumes(n, 0.))
    volume = interior/n**3 - 3*SOLID_M3 - blocked
    return faces, volume, ends, ends/n**2


def parse(cells, mode, step, *, periodic_slab=False):
    if len(cells) != len(HEADER):
        raise ValueError(f"Expected a complete {mode} step {step}")
    row = dict(zip(HEADER, cells, strict=True))
    if row["backend"] not in ("cpu-mg", "cuda-mg"):
        raise ValueError("Unexpected backend")
    if row["mode"] != mode or row["step"] != str(step):
        raise ValueError(f"Expected {mode} step {step}")
    for key, value in row.items():
        if key in ("backend", "mode"):
            continue
        if key in ("fine_n", "passes", "step", "interior_faces", "interface_faces"):
            if not value.isascii() or not value.isdigit():
                raise ValueError(f"Expected a nonnegative integer for {key}")
            row[key] = int(value)
            continue
        if not value.isascii() or value.strip() != value or "_" in value:
            raise ValueError(f"Malformed {key}")
        try:
            row[key] = float(value)
        except ValueError as error:
            raise ValueError(f"Malformed {key}") from error
        if not math.isfinite(row[key]):
            raise ValueError(f"Nonfinite {key}")
    if row["fine_n"] not in range(32, 129, 16) or not 1 <= row["passes"] <= 32:
        raise ValueError("Invalid fine_n or passes")
    dt = SLAB_DT_S if periodic_slab else DT_S
    if row["dt_s"] != dt or row["time_s"] != step*dt:
        raise ValueError(f"Expected consecutive {1000*dt:g} ms steps")
    if min(row["uniform_step_s"], row["nested_step_s"]) <= 0:
        raise ValueError("Expected positive elapsed step times")
    for keys in (REFERENCE, LOADS):
        pressure, viscous, drag = (row[k] for k in keys)
        expected = pressure + viscous
        if not math.isfinite(expected) or abs(expected-drag) > 2*math.ulp(expected):
            raise ValueError(f"Inconsistent {keys[2]} with pressure and viscous force")
    for region in ("interior", "interface"):
        if not 0 <= row[region+"_rms_m_s"] <= row[region+"_max_m_s"]:
            raise ValueError(f"Invalid {region} RMS or maximum speed difference")
    return row


def load(path, *, periodic_slab=False) -> list[dict]:
    """Read a complete paired study, keeping SI fields and the original order."""
    rows = []
    references = {}
    with Path(path).open(encoding="utf-8", newline="") as stream:
        reader = csv.reader(stream, strict=True)
        try:
            if tuple(next(reader, ())) != HEADER:
                raise ValueError("Expected the voxel_interface_accuracy CSV header")
            for mode in (SLAB_MODES if periodic_slab else MODES):
                for step in (SLAB_STEPS if periodic_slab else STEPS):
                    row = parse(next(reader, ()), mode, step, periodic_slab=periodic_slab)
                    if not rows:
                        weights = geometry(row["fine_n"], periodic_slab=periodic_slab)
                        for key, expected in zip(WEIGHTS, weights, strict=True):
                            if not math.isclose(row[key], expected, rel_tol=0., abs_tol=2e-11):
                                raise ValueError(f"Incorrect bracket {key}")
                    elif any(row[k] != rows[0][k] for k in (*RUN, *WEIGHTS)):
                        raise ValueError("Changed controls or paired grid geometry")
                    reference = tuple(row[k] for k in (*REFERENCE, "uniform_step_s"))
                    if references.setdefault(step, reference) != reference:
                        raise ValueError(f"Changed uniform reference at step {step}")
                    rows.append(row)
            if next(reader, None) is not None:
                raise ValueError("Unexpected trailing interface row")
        except (ValueError, ArithmeticError, csv.Error) as error:
            raise ValueError(f"{path} line {reader.line_num} — {error}") from error
    return rows


def audit(paths, *, periodic_slab=False):
    summaries = []
    for path in paths:
        rows = load(path, periodic_slab=periodic_slab)
        for mode in (SLAB_MODES if periodic_slab else MODES):
            group = [r for r in rows if r["mode"] == mode]
            result = {key: group[0][key] for key in (*RUN, "mode")}
            for key in LOADS:
                delta = max(abs(r[key] - r["uniform_"+key]) for r in group)
                if not math.isfinite(delta):
                    raise ValueError(f"{path} — Nonfinite {mode} difference in {key}")
                result["peak_abs_delta_"+key] = delta
            for key in NORMS:
                result["peak_"+key] = max(r[key] for r in group)
            for kind in ("uniform", "nested"):
                result[kind+"_elapsed_s"] = math.fsum(r[kind+"_step_s"] for r in group)
            summaries.append(result)
    return summaries


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--periodic-slab", action="store_true")
    parser.add_argument("inputs", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        rows = audit(args.inputs, periodic_slab=args.periodic_slab)
    except (OSError, ValueError, ArithmeticError) as error:
        parser.error(str(error))
    writer = csv.DictWriter(sys.stdout, SUMMARY, lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
