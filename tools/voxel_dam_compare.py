r"""Compare saved Rheon and Surrogate Lab PLIC dam-break worker histories.

Capture the 24-cell blocked case for five seconds in Bash, checking both exits.

    printf 'step\n%.0s' {1..300} | target/release/examples/voxel_live dam3d-block 24 12 8 20 90 > rheon.jsonl
    printf 'step\n%.0s' {1..150} | ../rheon-surrogate-lab/target/release/moving-solids-mac --live dam3d-block 24 > lab.jsonl
    python3 -BS tools/voxel_dam_compare.py rheon.jsonl lab.jsonl --seconds 5

Use dam3d-block or dam3d-empty with 24 or 48 cells along x. Check the
fraction field and volume diagnostics at 60 Hz (Rheon) and 30 Hz (Lab).
Report common physical times at 30 Hz. Internal timesteps and pressure solves
can differ. Both runs are numerical solutions. Agreement cannot establish
physical accuracy.

Volumes in litres integrate alpha over the selected cells. Downstream starts
at x = 0.75 m even in the empty tank. Mixed means 0.01 < alpha < 0.99.
Half means alpha >= 0.5, a measure of how much water a binary surface can
omit. This is independent of rendering and counts partial water by volume.
"""

import argparse
import csv
import json
import math
from pathlib import Path
import sys


def unique_object(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("duplicate JSON field")
    return fields


def finite(value):
    return type(value) in (int, float) and math.isfinite(value)


def check(value, expected, field):
    # Allow binary64 clock accumulation and different summation orders in SI.
    if not finite(value) or abs(value - expected) > 1e-12:
        raise ValueError(f"inconsistent {field}")


def preset(model, worker):
    if not isinstance(model, dict):
        raise ValueError("missing initial model")
    solver = model["solver"]
    if worker == "rheon":
        if model["engine"] != "rheon" or solver not in (
            "Rheon · Water/Air",
            "Rheon · Water/Air PLIC",
        ):
            raise ValueError("expected Rheon Water/Air")
    elif solver != "mask-voxel-mac-plic-dam-break-v2":
        raise ValueError("expected Lab dam PLIC v2")
    scene = model["scenario"]
    if scene not in ("dam3d-block", "dam3d-empty"):
        raise ValueError("unsupported dam scenario")
    grid = model["grid"]
    if grid not in ([24, 12, 8], [48, 24, 16]) or any(type(n) is not int for n in grid):
        raise ValueError("unsupported dam grid")
    density = 20 * (grid[0] // 24)
    if type(model["voxels_per_m"]) is not int or model["voxels_per_m"] != density:
        raise ValueError("invalid voxels_per_m")
    check(model["voxel_size_m"], 1 / density, "voxel_size_m")
    check(model["transfer_x_m"], 0.75, "transfer_x_m")
    extent = model["extent_m"]
    if not isinstance(extent, list) or len(extent) != 3:
        raise ValueError("invalid extent_m")
    for length, n in zip(extent, grid, strict=True):
        check(length, n / density, "extent_m")
    return scene, grid[0], solver, (1 / density) ** 3


def initial_column(scene, nx):
    scale = nx // 24
    for z in range(8 * scale):
        for y in range(12 * scale):
            for x in range(nx):
                if (
                    scene == "dam3d-block"
                    and 13 * scale <= x < 15 * scale
                    and y < 3 * scale
                    and scale <= z < 7 * scale
                ):
                    yield -1
                else:
                    yield int(x < 6 * scale and y < 6 * scale)


def measure(record, initial, nx, volume, time):
    frame = record["frame"]
    stats = record["diagnostics"]
    check(frame["t_s"], time, "frame clock")
    check(stats["t_s"], time, "diagnostic clock")
    alpha = frame["alpha"]
    if not isinstance(alpha, list) or len(alpha) != len(initial):
        raise ValueError("wrong alpha count")
    for value, start in zip(alpha, initial, strict=True):
        if not finite(value):
            raise ValueError("invalid numeric fraction")
        if (start == -1 and value != -1) or (start != -1 and not 0 <= value <= 1):
            raise ValueError("invalid fraction or solid mask")
        if time == 0 and value != start:
            raise ValueError("wrong initial column")

    block_end = 15 * (nx // 24)
    downstream = [a for i, a in enumerate(alpha) if i % nx >= block_end]
    water = volume * math.fsum(a for a in alpha if a > 0)
    mixed = volume * math.fsum(a for a in alpha if 0.01 < a < 0.99)
    beyond = volume * math.fsum(downstream)
    check(stats["water_m3"], water, "water_m3")
    check(stats["mixed_water_m3"], mixed, "mixed_water_m3")
    check(stats["water_beyond_block_m3"], beyond, "water_beyond_block_m3")
    half = [a for a in alpha if a >= 0.5]
    beyond_half = [a for a in downstream if a >= 0.5]
    return dict(
        water_l=1000 * water,
        mixed_l=1000 * mixed,
        downstream_l=1000 * beyond,
        half_cells=len(half),
        half_water_l=1000 * volume * math.fsum(half),
        downstream_half_cells=len(beyond_half),
        downstream_half_water_l=1000 * volume * math.fsum(beyond_half),
    )


def history(stream, worker, seconds):
    rate = 60 if worker == "rheon" else 30
    samples = []
    for index in range(rate * seconds + 1):
        try:
            # 48 x 24 x 16 binary64 fractions and a small metadata envelope.
            line = stream.readline(512 * 1024)
            if not line.endswith(b"\n"):
                raise ValueError("missing, incomplete or oversized frame")
            record = json.loads(line.decode("utf-8"), object_pairs_hook=unique_object)
            if index == 0:
                scene, nx, solver, volume = preset(record["model"], worker)
                initial = tuple(initial_column(scene, nx))
            elif record["model"] is not None:
                raise ValueError("unexpected model change")
            sample = measure(record, initial, nx, volume, index / rate)
            if index % (rate // 30) == 0:
                samples.append(sample)
        except (KeyError, TypeError, OverflowError, RecursionError, ValueError) as exc:
            raise ValueError(f"{worker} frame {index}: {exc}") from exc
    if stream.read(1):
        raise ValueError(f"{worker} extra data after {seconds} s")
    return (scene, nx), solver, samples


def compare(rheon, lab, seconds):
    if seconds < 1:
        raise ValueError("expected a positive duration in seconds")
    case, solver, native = history(rheon, "rheon", seconds)
    other, lab_solver, reference = history(lab, "lab", seconds)
    if case != other:
        raise ValueError("mismatched scenes or grids")
    scene, nx = case
    rows = []
    for index, (a, b) in enumerate(zip(native, reference, strict=True)):
        row = dict(
            scene=scene,
            nx=nx,
            t_s=index / 30,
            rheon_solver=solver,
            lab_solver=lab_solver,
        )
        row.update((f"rheon_{key}", value) for key, value in a.items())
        row.update((f"lab_{key}", value) for key, value in b.items())
        rows.append(row)
    return rows


def main():
    parser = argparse.ArgumentParser(
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
        allow_abbrev=False,
    )
    parser.add_argument("rheon", type=Path)
    parser.add_argument("lab", type=Path)
    parser.add_argument("--seconds", type=int, required=True)
    args = parser.parse_args()
    try:
        with args.rheon.open("rb") as rheon, args.lab.open("rb") as lab:
            rows = compare(rheon, lab, args.seconds)
    except (OSError, ValueError) as exc:
        parser.error(str(exc))
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
