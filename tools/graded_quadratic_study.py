"""Test two stress relations on the same accepted SST fields in eight cases.

All coefficients are fixed before scoring. No measured stress is used to
infer an eddy viscosity. Compare the simulated gradient and a gradient from
neighbouring measured profiles with each target station omitted in turn.
Requires local pinned inputs. --run and --compare each create a new directory.
"""

import argparse
from concurrent.futures import ProcessPoolExecutor
import csv
from itertools import groupby, product
import math
from pathlib import Path
import subprocess

import backstep_growth as growth
import backstep_quadratic as law
import backstep_reference
import graded_growth_study as study
import graded_quadratic_profiles as profiles
import graded_quadratic_report as report

STATIONS = growth.STATIONS[2:-1]
HEIGHTS = growth.HEIGHTS[1:-1]
WINDOWS = (40, 80, 120)


def scenarios():
    # At 20 lower layers, match the half-step clock for both X resolutions.
    return [
        r for r in study.scenarios() if r.nz == 1 and (not r.half or r.height == 20)
    ]


def launch(root, binary, run):
    command = run.command(root, binary)
    command.insert(command.index("--growth") + 1, "--stresses")
    with (root / "logs" / run.name).open("xb") as log:
        subprocess.run(command, stdout=log, stderr=log, check=True)
    return run.name


def points(run, means, holdout, history):
    """Attach measurements after collecting all frozen-field predictions."""
    observed = {(p["x"], p["y"]): p for p in holdout}
    keys = list(product(WINDOWS, STATIONS, HEIGHTS))
    if (
        len(observed) != len(holdout)
        or set(observed) != set(product(STATIONS, HEIGHTS))
        or set(means) != set(keys)
    ):
        raise ValueError("Missing or unexpected stress locations")
    applied = {(p["end_s"], p["x"], p["y"]): p for p in history}
    for end, x, y in keys:
        point = observed[x, y]
        base = applied.get((end, x, y))
        if (
            not point["holdout"]
            or base is None
            or base["case"] != run.name
            or base["measured_shear_pa"] != point["shear_pa"]
        ):
            raise ValueError("Mismatched station, case or reference")
        row = dict(
            case=run.name,
            start_s=end - 40,
            end_s=end,
            x=x,
            y=y,
            measured_n=point["normal_pa"],
            measured_s=point["shear_pa"],
            applied_s=base["modeled_pa"],
            **means[end, x, y],
        )
        if not all(math.isfinite(v) for k, v in row.items() if k != "case"):
            raise ValueError("Nonfinite stress profile")
        yield row


def score(root, reference, run):
    # First check the baseline inlet, growth diagnostic, accepted budgets and clock.
    _, history = study.score(root, reference, run)
    holdout = list(law.rows(growth.load(reference), holdout=True))
    means = profiles.average(root / "runs" / run.name, run, holdout)
    return list(points(run, means, holdout, history))


def summarize(group, station):
    """Normal and shear residuals carry equal weight in physical units."""
    first = group[0]
    result = dict(
        case=first["case"],
        start_s=first["start_s"],
        end_s=first["end_s"],
        x=station,
        count=len(group),
    )
    norm = math.hypot(*(p[k] for p in group for k in ("measured_n", "measured_s")))
    if not math.isfinite(norm) or norm <= 0:
        raise ValueError("Unresolved measured stress norm")
    result["measured_norm_pa"] = norm

    def residual(key, component):
        return math.hypot(*(p[key] - p["measured_" + component] for p in group))

    result["applied_s_rmse_pa"] = residual("applied_s", "s") / math.sqrt(len(group))
    for source in ("", "holdout_"):
        for model in profiles.MODELS:
            key = source + model
            dn = residual(key + "_n", "n")
            ds = residual(key + "_s", "s")
            result[key + "_joint_error"] = math.hypot(dn, ds) / norm
            result[key + "_n_rmse_pa"] = dn / math.sqrt(len(group))
            result[key + "_s_rmse_pa"] = ds / math.sqrt(len(group))
            result[key + "_limited_fraction"] = math.fsum(
                p[key + "_limited"] for p in group
            ) / len(group)
    return result


def summaries(rows):
    for _, window in groupby(rows, key=lambda p: (p["case"], p["end_s"])):
        group = list(window)
        if [(p["x"], p["y"]) for p in group] != list(product(STATIONS, HEIGHTS)):
            raise ValueError("Invalid order or incomplete window")
        for station, knots in groupby(group, key=lambda p: p["x"]):
            yield summarize(list(knots), station)
        yield summarize(group, "all")


def publish(output, reference, rows):
    if output.exists():
        raise ValueError("Use a new output directory")
    if [(r["case"], r["end_s"], r["x"], r["y"]) for r in rows] != list(
        product((r.name for r in scenarios()), WINDOWS, STATIONS, HEIGHTS)
    ):
        raise ValueError("Unexpected run matrix")
    scores = list(summaries(rows))
    html = report.render(rows)
    bounds = [
        s for holdout in (False, True) for s in law.stations(reference, holdout=holdout)
    ]
    output.mkdir()
    for name, data in [
        ("profiles", rows),
        ("stations", scores),
        ("direction_bounds", bounds),
    ]:
        with (output / (name + ".csv")).open("x", newline="") as f:
            writer = csv.DictWriter(f, fieldnames=list(data[0]), lineterminator="\n")
            writer.writeheader()
            writer.writerows(data)
    (output / "index.html").write_text(html, encoding="utf-8")
    print(f"{len(rows)} profile comparisons and {len(scores)} station or pooled scores")


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("reference", type=Path)
    parser.add_argument("root", type=Path)
    parser.add_argument("--jobs", type=int, default=1)
    choice = parser.add_mutually_exclusive_group(required=True)
    choice.add_argument("--run", type=Path, metavar="EXECUTABLE")
    choice.add_argument("--compare", type=Path, metavar="DIR")
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error("Expected positive --jobs")
    try:
        data = growth.load(args.reference)
        runs = scenarios()
        if args.run:
            binary = args.run.resolve(strict=True)
            study.prepare(args.root, backstep_reference.load(args.reference))
            task, source = launch, binary
        else:
            if args.compare.exists():
                raise ValueError("Use a new output directory")
            task, source = score, args.reference
        with ProcessPoolExecutor(max_workers=min(args.jobs, len(runs))) as pool:
            tasks = [pool.submit(task, args.root, source, r) for r in runs]
            if args.run:
                for t in tasks:
                    print("Completed", t.result(), flush=True)
            else:
                publish(args.compare, data, [p for t in tasks for p in t.result()])
    except (
        ValueError,
        ArithmeticError,
        csv.Error,
        OSError,
        subprocess.CalledProcessError,
    ) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
