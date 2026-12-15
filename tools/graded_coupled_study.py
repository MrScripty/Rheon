"""Run or compare ten matched linear and quadratic backward-step cases.

See docs/implementation/voxel-coupled-stress.md. Use fresh directories
for --run and --compare. Both use the local pinned experimental inputs.
"""

import argparse
from concurrent.futures import ProcessPoolExecutor
import csv
from itertools import product
import math
from pathlib import Path
import subprocess

import backstep_growth as growth
import backstep_quadratic as directions
import backstep_reference
import graded_coupled_compare as compare
import graded_coupled_energy as energy
import graded_coupled_report as report
import graded_coupled_shear as shear
import graded_growth_study as study
import graded_quadratic_study as frozen

LAWS = ("linear", "qcr2000")
BASELINE = "limited_x4_y20"


def scenarios():
    return [
        run
        for run in study.scenarios()
        if run.name in ("limited_z4_s0_a2", "limited_z4_travel")
        or (run.nz == 1 and (not run.half or run.height == 20))
    ]


def command(root, binary, run, law):
    args = run.command(root / law, binary)
    after = args.index("--growth") + 1
    options = ["--stresses"] if run.name == BASELINE else []
    if law == "qcr2000":
        options.append("--qcr2000")
    args[after:after] = options
    return args


def launch(root, binary, run, law):
    with (root / law / "logs" / run.name).open("xb") as log:
        subprocess.run(
            command(root, binary, run, law), stdout=log, stderr=log, check=True
        )
    return f"{run.name} {law}"


def point_scores(directory, ref, run, law, profiles):
    # At the same locations, distinguish a change in the fields from
    # a change in where the stress is formed and sampled on the grid.
    withheld = list(directions.rows(growth.load(ref), holdout=True))
    means = frozen.profiles.average(directory, run, withheld)
    rows = list(frozen.points(run, means, withheld, profiles))
    for result in frozen.summaries(rows):
        yield dict(law=law, **result)


def score(root, ref, run):
    linear, coupled = (root / law / "runs" / run.name for law in LAWS)
    reference = backstep_reference.load(ref)
    measured = growth.load(ref)
    checked = energy.check(coupled)
    base = compare.score(linear, reference, measured)
    trial = compare.score(coupled, reference, measured, coupled_steps=checked)
    compare.check_pair(base[0][0], trial[0][0])
    if base[0][0]["case"] != run.name:
        raise ValueError(f"Unexpected scenario in {run.name}")
    result = [a + b for a, b in zip(base, trial, strict=True)]
    energies = []
    for end in frozen.WINDOWS:
        window = [r for r in checked if end - 40 < r["time"] <= end]
        energies.append(dict(case=run.name, **energy.summary(window)))
    estimates = []
    if run.name == BASELINE:
        for law, folder, profiles in zip(
            LAWS, (linear, coupled), (base[2], trial[2]), strict=True
        ):
            estimates.extend(point_scores(folder, ref, run, law, profiles))
    changes = (
        list(shear.decompose(linear, coupled, run, base[2], trial[2]))
        if run.nz == 1
        else []
    )
    return (*result, energies, estimates, changes)


def publish(output, groups):
    summaries, stations, points, energies, estimates, changes = (
        [row for group in parts for row in group] for parts in zip(*groups, strict=True)
    )
    runs = scenarios()
    windows = [(r.name, law, t) for r, law, t in product(runs, LAWS, frozen.WINDOWS)]
    if [(s["case"], s["law"], s["end_s"]) for s in summaries] != windows:
        raise ValueError("Missing or unexpected paired scenario")
    if [(r["case"], r["end_s"]) for r in energies] != [
        (c, t) for c, law, t in windows if law == "qcr2000"
    ]:
        raise ValueError("Incomplete quadratic energy windows")
    matches = {
        (s["law"], s["end_s"]): s["matched_shear_rmse_pa"]
        for s in summaries
        if s["case"] == BASELINE
    }
    pooled = {
        (r["law"], r["end_s"]): r["applied_s_rmse_pa"]
        for r in estimates
        if r["x"] == "all"
    }
    if pooled.keys() != matches.keys() or any(
        not math.isclose(v, pooled[k], rel_tol=1e-12) for k, v in matches.items()
    ):
        raise ValueError("Inconsistent matched shear comparison")
    html = report.render(summaries, stations, points)
    output.mkdir()
    for name, rows in (
        ("summary", summaries),
        ("stations", stations),
        ("profiles", points),
        ("energy", energies),
        ("point_scores", estimates),
        ("shear_changes", changes),
    ):
        with (output / (name + ".csv")).open("x", newline="") as f:
            writer = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)
    (output / "index.html").write_text(html, encoding="utf-8")
    print(
        f"{len(runs)} pairs, {len(summaries)} windows and {len(points)} profile samples"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("reference", type=Path)
    parser.add_argument("study", type=Path)
    parser.add_argument("--jobs", type=int, default=1)
    choice = parser.add_mutually_exclusive_group(required=True)
    choice.add_argument("--run", type=Path, metavar="BINARY")
    choice.add_argument("--compare", type=Path, metavar="OUTPUT")
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error("Expected positive --jobs")
    try:
        growth.load(args.reference)
        runs = scenarios()
        work = list(product(runs, LAWS)) if args.run else runs
        with ProcessPoolExecutor(max_workers=min(args.jobs, len(work))) as pool:
            if args.run:
                binary = args.run.resolve(strict=True)
                args.study.mkdir()
                for law in LAWS:
                    study.prepare(
                        args.study / law, backstep_reference.load(args.reference)
                    )
                futures = [
                    pool.submit(launch, args.study, binary, r, law) for r, law in work
                ]
                for f in futures:
                    print("Completed", f.result(), flush=True)
            else:
                if args.compare.exists():
                    raise ValueError("Use a new report directory")
                futures = [
                    pool.submit(score, args.study, args.reference, r) for r in runs
                ]
                publish(args.compare, [f.result() for f in futures])
    except (
        OSError,
        ValueError,
        ArithmeticError,
        csv.Error,
        subprocess.CalledProcessError,
    ) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
