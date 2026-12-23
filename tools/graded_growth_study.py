"""Run and check the measured shear-layer growth study for the graded step.

Use a fresh directory with --run. With --compare, point to the existing
study and provide a new output directory and pinned CFL3D files. The
measurement and CFD directories must already be populated. Offline only.
"""

import argparse
from concurrent.futures import ProcessPoolExecutor
import csv
from dataclasses import dataclass
from functools import lru_cache
from hashlib import sha256
from itertools import product
import math
from pathlib import Path
import struct
import subprocess

import backstep_anisotropy as anisotropy
import backstep_growth as growth
import backstep_reference
import graded_backstep_compare as graded
import graded_growth_compare
import graded_growth_report
from graded_wake_study import Run, schedule, write


@dataclass(frozen=True)
class Scenario:
    mode: str
    x: int
    height: int
    half: bool = False
    nz: int = 1
    seed: int = 0  # hundredths of 1 m/s at startup
    amplitude: int = 0  # percent of the local imposed U
    vortex_hz: float | None = None  # 0 Hz is a steady crossflow

    @property
    def name(self):
        if self.vortex_hz is not None:
            suffix = "travel" if self.vortex_hz else "fixed"
            return f"{self.mode}_z{self.nz}_{suffix}"
        if self.nz > 1:
            return f"{self.mode}_z{self.nz}_s{self.seed}_a{self.amplitude}"
        suffix = "_half" if self.half else ""
        return f"{self.mode}_x{self.x}_y{self.height}{suffix}"

    @property
    def clock(self):
        return "half.csv" if self.half else "clock.csv"

    def command(self, root, binary):
        args = [
            binary,
            root / "inlet" / f"y{self.height}.csv",
            root / "runs" / self.name,
            self.x,
            14,
            0.03125,
            120,
            self.nz,
            1,
            self.mode,
            self.seed / 100,
            "--growth",
        ]
        if self.amplitude:
            args.extend(["--inlet-mode", self.amplitude / 100])
        if self.vortex_hz is not None:
            args.extend(["--inlet-vortex", 0.05, self.vortex_hz])
        return list(map(str, args + ["--clock", root / self.clock]))


def scenarios():
    # Start long runs first. The mesh comparisons use a common half-step
    # schedule because the fine limited mesh can reject the longer clock.
    for nz, seed, amplitude in [(8, 0, 2), (4, 0, 0), (4, 2, 0), (4, 0, 2), (4, 0, 10)]:
        yield Scenario("limited", 4, 20, nz=nz, seed=seed, amplitude=amplitude)
    for hz in (0.0, 0.25):
        yield Scenario("limited", 4, 20, nz=4, vortex_hz=hz)
    for (x, half), mode, y in product(
        [(8, True), (4, True), (4, False)], ["limited", "donor"], [20, 8]
    ):
        yield Scenario(mode, x, y, half)


def inlet(reference, height):
    return Run("plane", "limited", "both", 4, height).grid(reference)


def prepare(root, reference):
    root.mkdir()
    for sub in ("runs", "logs", "inlet"):
        (root / sub).mkdir()
    for height in (8, 20):
        write(
            root / "inlet" / f"y{height}.csv",
            graded.INLET.split(","),
            inlet(reference, height),
        )
    for half, name in enumerate(("clock.csv", "half.csv")):
        write(root / name, ("step", "time", "dt"), schedule(bool(half)))


def launch(root, binary, run):
    with (root / "logs" / run.name).open("xb") as log:
        subprocess.run(run.command(root, binary), stdout=log, stderr=log, check=True)
    return run.name


@lru_cache(maxsize=2)
def clock_digest(half):
    digest = sha256()
    for row in schedule(half):
        digest.update(struct.pack(">Qdd", *row))
    return digest.hexdigest()


def check_run(run, rows):
    expected = dict(
        case=run.name,
        mode=run.mode,
        x_per_h=run.x,
        height=run.height,
        ny=64 + run.height,
        nz=run.nz,
        disturbance_m_s=run.seed / 100,
        inlet_amplitude=run.amplitude / 100,
        vortex_amplitude_m_s=0.05 if run.vortex_hz is not None else 0.0,
        vortex_frequency_hz=run.vortex_hz or 0.0,
        scalar_x="donor",
        downstream_h=14,
        dt_max=0.03125,
        span_h=1,
        samples=120,
        clock_sha256=clock_digest(run.half),
        retries=0,
    )
    stations = list(product((40, 80, 120), growth.STATIONS))
    if [(r.get("end_s"), r.get("x")) for r in rows] != stations:
        raise ValueError(f"Incomplete growth history for {run.name}")
    for row in rows:
        for key, value in expected.items():
            if row.get(key) != value:
                raise ValueError(f"Unexpected {key} in {run.name}")


def score(root, reference, run):
    directory = root / "runs" / run.name
    expected = inlet(backstep_reference.load(reference), run.height)
    with (directory / "inlet.csv").open(newline="") as stream:
        actual = [graded.numbers(row) for row in graded.table(stream, graded.INLET)]
    if actual != [tuple(row) for row in expected]:
        raise ValueError(f"Unexpected inlet values for {run.name}")
    results = graded_growth_compare.compare(directory, growth.load(reference))
    check_run(run, results[0])
    return results


def stress_comparison(pt, observed):
    """Separate local temporal fluctuations from fixed span structure.

    For the two-component fit keep gradients and target stresses from the
    experiment. Ask how much of the mismatch could remain if the measured
    mean field also carried these simulated temporal covariances. This is a
    sensitivity test. The measured gradients are not solver gradients.
    """
    normal = (pt["plane_time_u2"] - pt["plane_time_v2"]) * 0.5
    shear = -pt["plane_time_uv"]
    result = dict(
        temporal_normal_pa=normal,
        temporal_shear_pa=shear,
        model_plus_time_pa=pt["modeled_pa"] + shear,
        measured_normal_pa=None,
        measured_fit_error_pa=None,
        min_stencil_error_pa=None,
        max_stencil_error_pa=None,
        all_normal_wrong_sign=None,
        all_shear_wrong_sign=None,
        remaining_fit_error_pa=None,
        remaining_normal_wrong_sign=None,
    )
    if observed is not None:
        fitted = anisotropy.fit(
            observed["normal_pa"] - normal,
            observed["shear_pa"] - shear,
            observed["a_s_inv"],
            observed["b_s_inv"],
            observed["gradient_rounding_s_inv"],
        )
        result.update(
            measured_normal_pa=observed["normal_pa"],
            measured_fit_error_pa=observed["residual_pa"],
            min_stencil_error_pa=observed["min_residual_pa"],
            max_stencil_error_pa=observed["max_residual_pa"],
            all_normal_wrong_sign=observed["all_normal_wrong_sign"],
            all_shear_wrong_sign=observed["all_shear_wrong_sign"],
            remaining_fit_error_pa=fitted["residual_pa"],
            remaining_normal_wrong_sign=fitted["normal_wrong_sign"],
        )
    return result


def aggregate(rows, points):
    """RMS over the same measured heights at each station."""
    by_location = {}
    for pt in points:
        key = pt["end_s"], pt["x"]
        by_location.setdefault(key, []).append(pt)
    for row in rows:
        x = row["x"]
        group = by_location.get((row["end_s"], x), [])
        if tuple(pt["y"] for pt in group) != (
            growth.UPPER if x == 0 else growth.HEIGHTS
        ):
            raise ValueError("Mismatched profile heights in growth study")

        def rms(key, other=None):
            return math.hypot(
                *(pt[key] - (pt[other] if other else 0) for pt in group)
            ) / math.sqrt(len(group))

        row.update(
            model_plus_time_rmse_pa=rms("model_plus_time_pa", "measured_shear_pa"),
            temporal_shear_rms_pa=rms("temporal_shear_pa"),
            stationary_shear_rms_pa=rms("stationary_uv"),
            temporal_normal_rms_pa=rms("temporal_normal_pa"),
        )


def fit_statistics(points):
    """Compare like locations using one fixed measured two-stress norm.

    Each measured knot has equal weight. Extremes select stencils per
    knot, so they bound sensitivity without assuming a common stencil.
    """
    groups = {}
    for point in points:
        if point["measured_normal_pa"] is None:
            continue
        key = (point["case"], point["start_s"], point["end_s"])
        groups.setdefault((*key, "all"), []).append(point)
        if 0.2 <= point["measured_u"] <= 0.7:
            groups.setdefault((*key, "layer"), []).append(point)
    for (case, start, end, region), rows in groups.items():
        reference = math.hypot(
            *(r[k] for r in rows for k in ("measured_normal_pa", "measured_shear_pa"))
        )
        if not math.isfinite(reference) or reference == 0:
            raise ValueError("Expected a finite positive measured stress norm")

        def ratio(k):
            return math.hypot(*(r[k] for r in rows)) / reference

        yield dict(
            case=case,
            start_s=start,
            end_s=end,
            region=region,
            count=len(rows),
            normal_sign_conflicts=sum(r["all_normal_wrong_sign"] for r in rows),
            shear_sign_conflicts=sum(r["all_shear_wrong_sign"] for r in rows),
            measured_norm_pa=reference,
            fit_residual_ratio=ratio("measured_fit_error_pa"),
            min_stencil_ratio=ratio("min_stencil_error_pa"),
            max_stencil_ratio=ratio("max_stencil_error_pa"),
            after_temporal_ratio=ratio("remaining_fit_error_pa"),
            max_temporal_normal_pa=max(abs(r["temporal_normal_pa"]) for r in rows),
            max_temporal_shear_pa=max(abs(r["temporal_shear_pa"]) for r in rows),
        )


def tables(reference, cfl, groups):
    """Keep missing CFL3D fields blank, never infer a missing V profile."""
    by_station = growth.cfl3d(cfl, reference)
    if set(by_station) != {1, 4, 6}:
        raise ValueError("Unexpected CFL3D stations")
    model = {x: growth.metrics(curve) for x, curve in by_station.items()}
    profiles = {
        (x, y): (u, shear)
        for x, curve in by_station.items()
        for y, u, _, shear in curve
    }
    locations = {(r["x"], r["y"]): r for r in anisotropy.rows(reference)}
    summaries, points = [], []
    for run, (rows, samples) in zip(scenarios(), groups, strict=True):
        check_run(run, rows)
        start = len(points)
        for pt in samples:
            location = pt["x"], pt["y"]
            u, shear = profiles.get(location, (None, None))
            points.append(
                dict(
                    pt,
                    cfl3d_u=u,
                    cfl3d_shear_pa=shear,
                    **stress_comparison(pt, locations.get(location)),
                )
            )
        aggregate(rows, points[start:])
        for row in rows:
            scores = model.get(row["x"], {})
            summaries.append(
                dict(row, **{"cfl3d_" + k: scores.get(k) for k in model[1]})
            )
    return summaries, points


def publish(output, summaries, points):
    output.mkdir()
    fits = list(fit_statistics(points))
    for name, rows in [
        ("stations", summaries),
        ("profiles", points),
        ("stress_fit", fits),
    ]:
        with (output / (name + ".csv")).open("x", newline="") as f:
            writer = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)
    (output / "index.html").write_text(
        graded_growth_report.render(summaries, points), encoding="utf-8"
    )
    print(
        f"{len(summaries)} station comparisons and {len(points)} profile points, {len(fits)} stress fits"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("reference", type=Path)
    parser.add_argument("root", type=Path)
    parser.add_argument("--jobs", type=int, default=1)
    option = parser.add_mutually_exclusive_group(required=True)
    option.add_argument("--run", type=Path, metavar="EXECUTABLE")
    option.add_argument("--compare", type=Path, metavar="DIR")
    parser.add_argument("--cfl3d", type=Path, metavar="DIR")
    args = parser.parse_args()
    if args.jobs < 1 or bool(args.cfl3d) != bool(args.compare):
        parser.error(
            "Use positive --jobs and supply --cfl3d only and always with --compare"
        )
    try:
        reference = growth.load(args.reference)
        runs = list(scenarios())
        with ProcessPoolExecutor(max_workers=min(len(runs), args.jobs)) as pool:
            if args.run:
                binary = args.run.resolve(strict=True)
                prepare(args.root, backstep_reference.load(args.reference))
                tasks = [pool.submit(launch, args.root, binary, run) for run in runs]
                for task in tasks:
                    print("Completed", task.result(), flush=True)
            else:
                if args.compare.exists():
                    raise ValueError("Choose a new report directory")
                tasks = [
                    pool.submit(score, args.root, args.reference, run) for run in runs
                ]
                publish(
                    args.compare,
                    *tables(reference, args.cfl3d, (t.result() for t in tasks)),
                )
    except (
        ValueError,
        ArithmeticError,
        csv.Error,
        OSError,
        subprocess.CalledProcessError,
    ) as e:
        parser.error(str(e))


if __name__ == "__main__":
    main()
