"""Run the Lab's own numerical checks in a fresh local qualification directory."""

import argparse
import csv
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import time

import numpy as np


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def write_json(path, report):
    with path.open("x", encoding="utf8") as output:
        json.dump(report, output, indent=2, allow_nan=False)
        output.write("\n")


def fields(path, counts, moving):
    """Read 71 time stamps and x-fast fractions from a checked staggered recording."""
    x, y, z = counts
    size = x * y * z
    mac = 3 * size + x * y + y * z + x * z
    dtype = np.dtype(
        [
            ("time", "<f8"),
            ("translation", "<f8", (int(moving),)),
            ("fraction", "<f4", (size,)),
            ("velocity", "<f4", (mac,)),
        ]
    )
    if path.stat().st_size != size + 71 * dtype.itemsize:
        raise ValueError(f"Unexpected recording size in {path}")
    solid = np.fromfile(path, dtype="u1", count=size)
    records = np.fromfile(path, dtype=dtype, offset=size)
    if (solid > 1).any() or not (solid == 0).any():
        raise ValueError(f"Invalid occupancy in {path}")
    np.testing.assert_allclose(records["time"], np.arange(71) / 10, atol=1e-12, rtol=0)
    return records["time"], records["fraction"][:, solid == 0].astype(float)


def measure(out, name, grid, moving=False):
    x, y, z, density = grid
    times, fractions = fields(out / f"{name}.bin", (x, y, z), moving)
    if not ((fractions >= 0) & (fractions <= 1)).all():
        raise ValueError(f"Out-of-bounds fraction in {name}")
    n = fractions.shape[1]
    # The count and the total in the minor phase answer different questions.
    # Thresholds are for reporting only. Every fraction enters the volume sums.
    rows = []
    for t, f in zip(times, fractions, strict=True):
        minor = np.minimum(f, 1.0 - f)
        rows.append(
            dict(
                time_s=t,
                fluid_cells=n,
                water_m3=f.sum() / density**3,
                dry_cells=int((f == 0).sum()),
                full_cells=int((f == 1).sum()),
                mixed_cells=int(((f > 0.01) & (f < 0.99)).sum()),
                minor_phase_m3=minor.sum() / density**3,
                traces_m3=minor[minor <= 1e-6].sum() / density**3,
            )
        )
    with (out / f"{name}.interface.csv").open("x", newline="") as csvfile:
        writer = csv.DictWriter(csvfile, fieldnames=rows[0])
        writer.writeheader()
        writer.writerows(rows)
    return dict(
        final_mixed_share=rows[-1]["mixed_cells"] / n,
        max_mixed_share=max(r["mixed_cells"] for r in rows) / n,
        final_water_m3=rows[-1]["water_m3"],
    )


def interactions(out, exe):
    from interactions.audit import inspect
    from interactions.record import generate
    from interactions.scenes import GRIDS

    for name, grid in GRIDS.items():
        _, record = generate(exe, out, name)
        info = inspect(out, name, record)
        info.update(measure(out, name, grid, moving=name == "blade"))
        yield name, info


def breadth(out, exe):
    from breadth.record import audit
    from breadth.scenes import catalog, initial_bytes, verify

    verify()
    for name, spec in catalog()["qualification"].items():
        seed = out / f"{name}.initial"
        field = out / f"{name}.bin"
        log = out / f"{name}.csv"
        with seed.open("xb") as stream:
            stream.write(initial_bytes(spec))
        start = time.monotonic()
        with log.open("x") as stream:
            subprocess.run(
                [exe, *map(str, spec[:5]), str(spec[-1]), seed, field],
                check=True,
                stdout=stream,
            )
        elapsed = time.monotonic() - start
        clock = np.loadtxt(log, delimiter=",")
        # The Lab's record.run writes its historical pin into every result.
        # Reuse the independent audit and attach our own recorder identity.
        info = audit(field, spec, clock)
        info.update(
            spec=spec,
            sha256=digest(field),
            csv_sha256=digest(log),
            initial_sha256=digest(seed),
            elapsed_s=elapsed,
            solver_steps=int(clock[-1, 1]),
            **measure(out, name, spec[1:5]),
        )
        yield name, info


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suite", choices=("interactions", "breadth", "all"))
    args = parser.parse_args()
    root = Path.cwd()
    sys.path.insert(0, str(root))
    manifest = root / "manifest.json"
    products = json.loads(manifest.read_text(encoding="utf8"))["recorders"]
    runs = {}
    for suite, run in (("interactions", interactions), ("breadth", breadth)):
        if args.suite not in (suite, "all"):
            continue
        exe = root / f"capture-{suite}"
        if digest(exe) != products[suite]["sha256"]:
            raise ValueError(f"Recorder identity mismatch for {suite}")
        out = root / "results" / suite
        out.mkdir(parents=True)
        results = {}
        for name, info in run(out, exe):
            results[name] = info
            write_json(out / f"{name}.json", info)
            print(
                f"{suite}/{name} passed the Lab checks, "
                f"{info['final_mixed_share']:.2%} mixed at 7 s",
                flush=True,
            )
        runs[suite] = results
    write_json(
        root / "qualification.json",
        dict(
            format="rheon-local-interface-check-v1",
            manifest_sha256=digest(manifest),
            diagnostics_sha256=digest(Path(__file__)),
            lab_sources={
                str(p.relative_to(root)): digest(p) for p in sorted(root.glob("*/*.py"))
            },
            runs=runs,
        ),
    )


if __name__ == "__main__":
    main()
