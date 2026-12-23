"""Compare actual wall dissipation and +X loads on the 3D open bracket.

Use NAME.patches.csv from voxel_wall_refinement --patch-work-csv, next to
NAME.history.csv, NAME.budget.csv and NAME.viscous.csv. This study assumes
the original geometry, 0.1 m/s integrated inlet, 6 ms ramp and 6 ms hold.
The driver does not record transport scheme or backend in these CSVs.
"""

import argparse
import csv
from itertools import groupby
import json
import math
from pathlib import Path

import numpy as np

from bracket_alignment_inputs import read_work
from bracket_edge_regions import REGIONS, fractions
import bracket_patches as patches
from bracket_startup import DUAL, TRACES, same_time


_HEADER = (*patches.HEADER, "shear_dissipation_w")
_FACES = tuple(patches.AREAS)
_RAMP_S = 0.006
_END_S = 0.012


def _momentum(path):
    """Recover the signed reaction from the staggered control volumes."""
    # read_case already checks the budget identities and force history
    # through read_budget. Use the actual exterior impulses here.
    with path.open(encoding="utf-8", newline="") as source:
        reader = csv.DictReader(source, strict=True)
        if not set((*DUAL, *TRACES)).issubset(reader.fieldnames or ()):
            raise ValueError("Expected dual momentum and viscous trace columns")
        for step, row in enumerate(reader, 1):
            v = {key: float(x) for key, x in row.items()}
            if (
                v["gravity_x_ns"]
                or v["outlet_pa"]
                or v["wall_shear_x_ns"]
                or (step == 1 and v["momentum_before_x_ns"])
            ):
                raise ValueError(
                    "Expected rest, free slip, zero X gravity and zero outlet pressure"
                )
            # Inlet pressure here uses the first cell centre. The separate
            # prescribed term accounts for the inlet half-cell acceleration.
            impulse = math.fsum(
                (
                    v["momentum_before_x_ns"],
                    -v["momentum_after_x_ns"],
                    v["dual_exterior_x_ns"],
                    v["prescribed_change_x_ns"],
                    v["inlet_pressure_x_ns"],
                    v["outlet_pressure_x_ns"],
                    v["inlet_viscosity_x_ns"],
                    v["outlet_viscosity_x_ns"],
                )
            )
            yield impulse / v["dt_s"], abs(v["closure_x_ns"])


def _geometry(edge, shape, path):
    """Index each patch once, with one set of band weights per face and cell."""
    planes = patches.translated_faces(edge, (0, 0, 0))
    coverage, weights = {}, {}
    face = np.empty(len(shape), dtype=int)
    axis = np.empty_like(face)
    area = np.empty(len(shape))
    fraction = np.empty((len(shape), len(REGIONS)))
    for i, (cell, x, y, z, ax, ay, az) in enumerate(shape.tolist()):
        if not cell.is_integer():
            raise ValueError(f"Non-integer cell at patch {i}")
        cell = int(cell)
        name, axis[i], area[i] = patches.classify(
            edge, cell, (x, y, z), (ax, ay, az), coverage, path, planes
        )
        face[i] = _FACES.index(name)
        # Every triangular fragment of the same clipped face receives
        # identical weights. This is equivalent to splitting its aggregate
        # force and power assuming a uniform density on that face in the cell.
        key = (name, cell)
        if key not in weights:
            split = fractions(edge, cell, name)
            weights[key] = [split[k] for k in REGIONS]
        fraction[i] = weights[key]
    patches.check_coverage(coverage, path)
    _, first, inverse = np.unique(shape[:, 0], return_index=True, return_inverse=True)
    groups = []
    for face_id in range(len(_FACES)):
        ids = np.flatnonzero(face == face_id)
        groups.append((ids, fraction[ids].T))
    return axis, area, first[inverse.reshape(-1)], groups


def _intervals(path, edge, history, *, dissipation=None, strips=None):
    """Stream one step at a time and retain only the group totals."""
    if (strips is None) == (dissipation is None):
        raise ValueError("Expected either an explicit work budget or a strip count")
    header = _HEADER if strips is None else (*patches.HEADER, "wall_strips")
    with path.open("rb") as source:
        if source.readline().rstrip(b"\r\n") != ",".join(header).encode():
            raise ValueError(f"Expected {header[-1]} patch header in {path}")
        count = 0
        for count, (step, lines) in enumerate(
            groupby(source, lambda s: s.partition(b",")[0]), 1
        ):
            if count > len(history["dt"]) or step != str(count).encode():
                raise ValueError(f"Invalid patch step sequence in {path}")
            i = count - 1
            # The bracket patch reader allows up to 500,000 fragments per step.
            a = np.loadtxt(
                lines, delimiter=",", comments=None, ndmin=2, max_rows=500_001
            )
            if (
                not 1 <= len(a) <= 500_000
                or a.shape[1] != len(header)
                or not np.isfinite(a).all()
                or not np.array_equal(a[:, 3], np.arange(len(a)))
            ):
                raise ValueError(f"Invalid patch data or indices at step {count}")
            if np.any(a[:, 1] != history["time"][i]) or np.any(
                a[:, 2] != history["dt"][i]
            ):
                raise ValueError(f"Patch clock disagrees with history at step {count}")
            if count == 1:
                shape = a[:, 4:11].copy()
                axis, area, first, groups = _geometry(edge, shape, path)
            elif not np.array_equal(a[:, 4:11], shape):
                raise ValueError(f"Patch geometry changed at step {count}")
            if np.any(a[np.arange(len(a)), 13 + axis] != 0):
                raise ValueError(f"Non-tangential shear at step {count}")
            if np.any(a[:, 12] != a[first, 12]):
                raise ValueError(f"Inconsistent cell pressures at step {count}")
            pressure = -a[:, 8] * a[:, 11]
            shear = area * a[:, 13]
            for key, force in (("pressure", pressure), ("viscous", shear)):
                if abs(force.sum() - history[key][i]) > 1e-11 * np.abs(force).sum():
                    raise ValueError(
                        f"Patch {key} force disagrees with history at step {count}"
                    )
            fields = [pressure, shear, -a[:, 8] * a[:, 12], area]
            if strips is None:
                power = a[:, 16]
                total, budget = dissipation[i]
                if np.any(power < 0) or math.fsum(power) - total > budget:
                    raise ValueError(f"Invalid patch dissipation at step {count}")
                fields.append(power)
            elif np.any(a[:, 16] != strips):
                raise ValueError(f"Incorrect wall strip count at step {count}")
            values = np.column_stack(fields)
            yield np.stack([weights @ values[ids] for ids, weights in groups])
    if count != len(history["dt"]):
        raise ValueError(f"Incomplete patch history in {path}")


def _loads(values):
    pressure, shear, cell, area, *power = values.tolist()
    return dict(
        pressure_n=pressure,
        shear_n=shear,
        drag_n=pressure + shear,
        cell_pressure_n=cell,
        area_m2=area,
        **({"patch_w": power[0]} if power else {}),
    )


def _report(groups, times, dt, momentum, total, closure):
    def mean(values):
        return math.fsum(v * h for v, h in zip(values, dt, strict=True)) / duration

    duration = math.fsum(dt)
    values = np.average(groups, axis=0, weights=dt)
    return dict(
        time_s=times[-1],
        dt_s=duration,
        momentum_n=mean(momentum),
        total_w=mean(total),
        closure_ns=max(closure),
        **_loads(values.sum(axis=(0, 1))),
        **_regions(values),
    )


def _regions(values):
    return dict(
        by_face={f: _loads(row) for f, row in zip(_FACES, values.sum(axis=1))},
        by_region={r: _loads(row) for r, row in zip(REGIONS, values.sum(axis=0))},
        by_face_region={
            f: {r: _loads(part) for r, part in zip(REGIONS, row)}
            for f, row in zip(_FACES, values)
        },
    )


def strip_regions(path, edge, strips, rows):
    """Return wall load partitions for implicit strips, which do not report power."""
    history = {
        k: [r[field] for r in rows]
        for k, field in (
            ("time", "time_s"),
            ("dt", "dt_s"),
            ("pressure", "pressure_n"),
            ("viscous", "shear_n"),
        )
    }
    with np.errstate(over="raise", invalid="raise"):
        groups = np.stack(list(_intervals(path, edge, history, strips=strips)))
        ramp = np.array(history["time"]) <= _RAMP_S + 1e-14
        dt = np.array(history["dt"])
        return {
            name: _regions(np.average(groups[mask], axis=0, weights=dt[mask]))
            for name, mask in (("ramp", ramp), ("hold", ~ramp))
        }


def summarize(path):
    """Return interval loads and time-weighted means, with peak absolute X closure in N s."""
    path = Path(path)
    if not path.name.endswith(".patches.csv"):
        raise ValueError("Expected NAME.patches.csv")
    prefix = path.with_suffix("")
    viscous = prefix.with_suffix(".viscous.csv")
    work = read_work(viscous)
    case = patches.read_case(f"{work.edge}={path}", _RAMP_S)
    if work.axis or not case.integrated or (case.target, case.ramp) != (0.1, _RAMP_S):
        raise ValueError(
            "Expected unshifted bracket with integrated 0.1 m/s, 6 ms inlet ramp"
        )
    if (work.time, work.dt) != (
        case.history["time"],
        case.history["dt"],
    ) or not same_time(work.time[-1], _END_S):
        raise ValueError("Expected matching clocks through 12 ms")
    # The driver's maximum divergence is 1e-8/s and the wet volume is
    # smaller than one cubic metre. Include signed backflow at the outlet.
    for dt, imbalance in zip(
        work.dt, case.history["transport"]["balance"], strict=True
    ):
        if abs(imbalance) > 1e-8 * dt:
            raise ValueError("Inlet and net outlet volumes disagree")
    with viscous.open(encoding="utf-8", newline="") as source:
        budgets = [
            float(row["work_budget_w"]) for row in csv.DictReader(source, strict=True)
        ]
    momentum, closure = zip(*_momentum(prefix.with_suffix(".budget.csv")))
    with np.errstate(over="raise", invalid="raise"):
        totals = list(zip(work.power, budgets, strict=True))
        loads = np.stack(
            list(_intervals(path, case.edge, case.history, dissipation=totals))
        )

        def report(s):
            return _report(
                loads[s],
                work.time[s],
                work.dt[s],
                momentum[s],
                work.power[s],
                closure[s],
            )

        return dict(
            edge=case.edge,
            method=case.method,
            rows=[report(slice(i, i + 1)) for i in range(len(work.dt))],
            ramp=report(slice(None, case.split)),
            hold=report(slice(case.split, None)),
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("patches", type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(summarize(args.patches), allow_nan=False, indent=2))
    except (ArithmeticError, OSError, ValueError, csv.Error) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
