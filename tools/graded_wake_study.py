"""Reproduce the 120 s graded wake study, including the two time schedules.

The run command builds a new directory. The compare command verifies all
histories there and writes the offline comparison into a new output directory.
Only backstep_reference.py and backstep_wake.py --fetch need the network.
"""

import argparse
from concurrent.futures import ProcessPoolExecutor
import csv
from dataclasses import dataclass
import json
import math
from pathlib import Path
import subprocess

import backstep_inlet
import backstep_wake
import graded_backstep_compare as graded
import graded_transport_compare as transport
import graded_wake_compare as regional


@dataclass(frozen=True)
class Run:
    group: str
    mode: str
    tag: str
    x: int
    below: int

    @property
    def name(self):
        suffix = {"runs": "", "plane": "_plane", "fine": "_half", "outlet": "_long"}[
            self.group
        ]
        return f"{self.mode}/{self.tag}{suffix}"

    @property
    def nz(self):
        return 1 if self.group in ("plane", "fine") else 4

    @property
    def outlet(self):
        return 24 if self.group == "outlet" else 14

    @property
    def half(self):
        return self.group == "fine"

    @property
    def clock(self):
        return "half.csv" if self.half else "clock.csv"

    def grid(self, ref):
        gap = None if self.tag.startswith("linear") else (0.1, 0.8)
        return backstep_inlet.graded_inlet(
            ref,
            min(self.below, 8),
            0.1,
            5,
            ledge=gap,
            roof=gap,
            max_below_dy={12: 0.125, 20: 0.0625}.get(self.below),
        )

    def folder(self, root):
        return root / self.group / self.mode / self.tag


def cases():
    for mode in ("donor", "limited"):
        for group in ("runs", "outlet", "plane"):
            yield Run(group, mode, "both_x4_y8", 4, 8)
            yield Run(group, mode, "both_b20_a64", 4, 20)
        yield Run("runs", mode, "both_x4_y4", 4, 4)
        yield Run("runs", mode, "both_x8_y8", 8, 8)
        yield Run("runs", mode, "both_b12_a64", 4, 12)
        yield Run("runs", mode, "linear_x4_y8", 4, 8)
        for x in (4, 8):
            for below in (8, 20):
                yield Run("fine", mode, f"both_x{x}_y{below}", x, below)
    # The limited 8/20 case exceeded the original stability bound.
    # Its matched refinement comparisons all use the halved schedule.
    yield Run("plane", "donor", "both_x8_b20_a64", 8, 20)


def schedule(half):
    step = ticks = 0
    parts = 2 if half else 1
    for second in range(120):
        if second < 9:
            intervals = [4] * 32
        elif 16 <= second < 28:
            intervals = [1] * 128
        elif second < 40:
            intervals = [2] * 64
        else:
            intervals = [3] * 42 + [2]
        for dt in intervals:
            for _ in range(parts):
                ticks += dt
                step += 1
                yield step, ticks / (128 * parts), dt / (128 * parts)


def write(path, header, rows):
    with path.open("x", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(header)
        writer.writerows(rows)


def simulate(args):
    root, binary, run, ref_dir = args
    ref = backstep_wake.load(ref_dir).reference
    directory = run.folder(root)
    directory.parent.mkdir(parents=True, exist_ok=True)
    source = root / "inlet" / (run.name.replace("/", "_") + ".csv")
    write(source, graded.INLET.split(","), run.grid(ref))
    subprocess.run(
        [
            binary,
            source,
            directory,
            str(run.x),
            str(run.outlet),
            ".03125",
            "120",
            str(run.nz),
            "1",
            run.mode,
            "--balance",
            "--clock",
            root / run.clock,
        ],
        check=True,
    )


def score(args):
    root, ref_dir, run = args
    wake = backstep_wake.load(ref_dir)
    directory = run.folder(root)
    c = graded.metadata(directory)
    centres, layers = transport.inlet(c)
    expected = run.grid(wake.reference)
    if (
        c
        != graded.Case(
            directory,
            run.x,
            run.outlet,
            0.03125,
            120,
            run.nz,
            1.0,
            len(expected),
            run.below,
        )
        or len(layers) != len(expected)
        or any(
            not math.isclose(v, w, rel_tol=1e-14, abs_tol=1e-15)
            for actual, planned in zip(layers, expected, strict=True)
            for v, w in zip(actual, planned, strict=True)
        )
        or transport.scalar_method(directory) != "donor"
    ):
        raise ValueError(f"Mesh, inlet or scalar choice changed in {run.name}")
    rate = math.fsum((hi - lo) * u for _, lo, hi, u, *_ in layers)
    metadata = dict(
        run=run.name,
        x_per_h=c.x_per_h,
        height=c.height,
        ny=c.ny,
        nz=c.nz,
        downstream_h=c.downstream_h,
        half_steps=int(run.half),
    )
    windows = []
    clock = iter(schedule(run.half))
    for n, (disturbance, _, dts, stats) in enumerate(
        transport.windows(
            wake.reference, c, centres, rate, run.mode, window=40, audit=True
        )
    ):
        if (
            disturbance != 0
            or stats["retries"] != 0
            or any(dt != next(clock, (None, None, None))[2] for dt in dts)
        ):
            raise ValueError(
                f"Disturbance, retries or time steps changed in {run.name}"
            )
        windows.append(dict(**metadata, start_s=n * 40, end_s=(n + 1) * 40, **stats))
    if next(clock, None) is not None or len(windows) != 3:
        raise ValueError(f"Incomplete run {run.name}")
    records = [dict(**metadata, **row) for row in regional.compare(wake, directory, 40)]
    return windows, records


def replication(root):
    """Compare full velocity and load histories for four matched controls."""
    for mode in ("donor", "limited"):
        for tag in ("both_x4_y8", "both_b20_a64"):
            maxima = {}
            for filename, header, indices in (
                ("profiles.csv", graded.PROFILES, 5),
                ("walls.csv", graded.WALLS, 4),
            ):
                with (
                    (root / "runs" / mode / tag / filename).open(newline="") as source,
                    (root / "plane" / mode / tag / filename).open(newline="") as other,
                ):
                    fields = header.split(",")[indices:]
                    differences = [0.0] * len(fields)
                    for a, b in zip(
                        graded.table(source, header),
                        graded.table(other, header),
                        strict=True,
                    ):
                        if (
                            a[:indices] != b[:indices]
                            or len(a) != indices + len(fields)
                            or len(b) != len(a)
                        ):
                            raise ValueError(
                                f"Mismatched {filename} positions in {mode}/{tag}"
                            )
                        for i, (left, right) in enumerate(
                            zip(
                                graded.numbers(a[indices:]),
                                graded.numbers(b[indices:]),
                                strict=True,
                            )
                        ):
                            differences[i] = max(differences[i], abs(left - right))
                    maxima.update(zip(fields, differences, strict=True))
            yield dict(run=f"{mode}/{tag}", **maxima)


def publish(output, results, root):
    windows = [row for group, _ in results for row in group]
    rows = [row for _, group in results for row in group]
    template = Path(__file__).with_name("graded_wake_view.html").read_text()
    data = json.dumps(rows, allow_nan=False, separators=(",", ":")).replace(
        "<", "\\u003c"
    )
    if template.count("__WAKE_DATA__") != 1:
        raise ValueError("Missing viewer data marker")
    symmetry = list(replication(root))
    output.mkdir()
    for name, table in (
        ("windows", windows),
        ("regions", rows),
        ("replication", symmetry),
    ):
        write(
            output / (name + ".csv"), table[0].keys(), (row.values() for row in table)
        )
    (output / "index.html").write_text(
        template.replace("__WAKE_DATA__", data), encoding="utf-8"
    )
    checks = sum(group[0]["run_flux_checks"] for _, group in results)
    print(
        len(results),
        "runs,",
        sum(r["steps"] for r in windows),
        "steps,",
        checks,
        "continuity checks",
    )
    print(sum(r["steps"] for r in rows), "balances,", len(rows), "region windows")
    print("Largest step residual (N s)", max(r["max_abs_residual_ns"] for r in rows))
    print(
        "Largest continuity difference (m/s)",
        max(r["run_max_flux_error_m_s"] for r in rows),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("reference", type=Path)
    parser.add_argument("root", type=Path)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--run", type=Path, metavar="BINARY")
    action.add_argument("--compare", type=Path, metavar="OUTPUT")
    parser.add_argument("--jobs", type=int, default=1)
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error("Use a positive worker count")
    root = args.root
    backstep_wake.load(args.reference)
    with ProcessPoolExecutor(max_workers=args.jobs) as workers:
        if args.run:
            binary = args.run.resolve(strict=True)
            root.mkdir()
            (root / "inlet").mkdir()
            for name, half in (("clock.csv", False), ("half.csv", True)):
                write(root / name, ("step", "time", "dt"), schedule(half))
            list(
                workers.map(
                    simulate, ((root, binary, run, args.reference) for run in cases())
                )
            )
        else:
            if args.compare.exists():
                parser.error("Choose a new comparison directory")
            results = list(
                workers.map(score, ((root, args.reference, run) for run in cases()))
            )
            publish(args.compare, results, args.root)


if __name__ == "__main__":
    main()
