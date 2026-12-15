"""Compare graded 2DBFS shear with signed Driver–Seegmiller covariance.

Require complete donor/TAG and limited/TAG runs on one accepted time history.
The scalar_x column records streamwise scalar transport for each pair.
Average each XY edge over the integer-second snapshots, then interpolate to
the same measured heights as the velocity comparison. With unit density and
reference speed, modeled_uv equals minus modeled_pa. The signed error and
bias use model minus measurement. Peaks retain the sign at maximum magnitude.

The molecular and numerical terms are separate diagnostics. numerical_pa is
centered_pa minus advective_pa, an equivalent shear from momentum transport.
The comparison uses the solver's mean of local modeled stresses throughout.
For --band, positive downward momentum flux excludes molecular shear on
both sides. Compare -(U V + u'v') with modeled_pa minus advective_pa
at the two edges under the reference density and speed of one.
"""

import argparse
import csv
import math
from pathlib import Path
import sys

import backstep_reference
from backstep_compare import metrics, sampler
from backstep_inlet import slab_mean
import graded_backstep_compare as graded
import graded_inlet_compare as inlet
from graded_transport_compare import BUDGET

SHEAR = (
    "step,time,x,j,y,du_dy_s,dv_dx_s,nu_t_m2_s,molecular_pa,modeled_pa,total_pa,"
    "advective_pa,centered_pa"
)
FIELDS = SHEAR.split(",")[5:]


def history(directory):
    """The paired audit already verifies step, time and dt against every file."""
    steps, clock = [], []
    with (directory / "budgets.csv").open(newline="") as stream:
        for row in graded.table(stream, BUDGET):
            step, time, dt = int(row[0]), float(row[1]), float(row[2])
            clock.append((step, time, dt))
            if time.is_integer():
                steps.append(step)
    return clock, steps


def edge(rows, step, time, x, j, y):
    row = graded.record(rows, SHEAR)
    position = (int(row[0]), float(row[1]), float(row[2]), int(row[3]), float(row[4]))
    if position != (step, time, x, j, y):
        raise ValueError(f"Invalid shear clock or position at t={time}, x={x}, j={j}")
    values = graded.numbers(row[5:])
    du, dv, nu_t, molecular, modeled, total, advective, centered = values
    # Separately averaged terms can differ at roundoff near a cancellation.
    if (
        nu_t < 0
        or not math.isclose(
            molecular, (du + dv) / backstep_reference.RE_H, rel_tol=1e-11, abs_tol=1e-14
        )
        or not math.isclose(total, molecular + modeled, rel_tol=1e-11, abs_tol=1e-14)
    ):
        raise ValueError(f"Invalid shear balance at t={time}, x={x}, j={j}")
    return (*values, centered - advective)


def windows(directory, steps, window):
    with (directory / "inlet.csv").open(newline="") as stream:
        # All interior faces, excluding both wall coordinates.
        y = [float(row[2]) for row in graded.table(stream, graded.INLET)][:-1]
    with (directory / "shear.csv").open(newline="") as stream:
        rows = graded.table(stream, SHEAR)
        for time, step in enumerate(steps, start=1):
            n = (time - 1) % window + 1
            if n == 1:
                mean = {x: [] for x in graded.STATIONS}
            for x in graded.STATIONS:
                for j, height in enumerate(y, start=1):
                    values = edge(rows, step, time, x, j, height)
                    if n == 1:
                        mean[x].append(list(values))
                    else:
                        trace = mean[x][j - 1]
                        for i, value in enumerate(values):
                            trace[i] += (value - trace[i]) / n
            if n == window:
                yield time, y, mean
        if next(rows, None) is not None:
            raise ValueError("Extra shear records")


def sample(points, y, fields):
    traces = {
        key: sampler(list(zip(y, values, strict=True)))
        for key, values in zip(
            (*FIELDS, "numerical_pa"), zip(*fields, strict=True), strict=True
        )
    }
    rows = []
    for p in points:
        if graded.SUPPORT.half_dy <= p.y <= 9 - graded.SUPPORT.half_dy:
            values = {k: f(p.y) for k, f in traces.items()}
            uv = -values["modeled_pa"]
            rows.append(
                dict(
                    y=p.y, measured_uv=p.uv, modeled_uv=uv, uv_error=uv - p.uv, **values
                )
            )
    if not rows:
        raise ValueError("No covered covariance measurements")
    return rows


def summary(rows):
    def norm(key):
        return math.hypot(*(r[key] for r in rows)) / math.sqrt(len(rows))

    errors = metrics("uv", [(r["measured_uv"], r["modeled_uv"]) for r in rows])
    measured = max(rows, key=lambda r: abs(r["measured_uv"]))
    modeled = max(rows, key=lambda r: abs(r["modeled_uv"]))
    return dict(
        count=len(rows),
        measured_uv_rms=norm("measured_uv"),
        modeled_uv_rms=norm("modeled_uv"),
        uv_bias=errors["mean_bias"],
        uv_rmse=errors["rms"],
        measured_uv_peak=measured["measured_uv"],
        measured_peak_y=measured["y"],
        modeled_uv_peak=modeled["modeled_uv"],
        modeled_peak_y=modeled["y"],
        numerical_rms_pa=norm("numerical_pa"),
        molecular_rms_pa=norm("molecular_pa"),
    )


def band_means(directory, limits, window):
    """Width-weight the profile slabs inside two common interior faces."""
    case = graded.metadata(directory)
    with (directory / "inlet.csv").open(newline="") as stream:
        y = [float(row[2]) for row in graded.table(stream, graded.INLET)][:-1]
    a, b = limits
    if not (a < b and a in y and b in y):
        raise ValueError("Expected two ordered interior Y faces for the band")
    lo, hi = y.index(a), y.index(b)
    # y[lo] is the face above cell lo. The next cell is the first in the band.
    weights = [(j, (y[j] - y[j - 1]) / (b - a)) for j in range(lo + 1, hi + 1)]
    averages = {}
    for _, t, fields in graded.snapshots(case, graded.centres(case)):
        if (t - 1) % window == 0:
            acc = {x: [] for x in graded.STATIONS}
        for x, values in acc.items():
            values.append(
                math.fsum(weight * fields["u", x][j] for j, weight in weights)
            )
        if t % window == 0:
            averages[t] = {x: math.fsum(values) / window for x, values in acc.items()}
    return lo, hi, averages


def band_score(points, y, fields, lo, hi, u):
    a, b = y[lo], y[hi]
    knots = [a, *(p.y for p in points if a < p.y < b), b]
    streamwise = sampler([(p.y, p.u) for p in points])
    vertical = sampler([(p.y, p.v) for p in points])
    observed = slab_mean(streamwise, knots)
    covariance = sampler([(p.y, p.uv) for p in points])
    result = dict(
        y_low=a,
        y_high=b,
        layers=hi - lo,
        measured_u=observed,
        u=u,
        u_error=u - observed,
    )
    for label, j in (("low", lo), ("high", hi)):
        edge_values = dict(zip((*FIELDS, "numerical_pa"), fields[j], strict=True))
        mean_flux = streamwise(y[j]) * vertical(y[j])
        uv = covariance(y[j])
        result[f"measured_uv_{label}"] = uv
        result[f"modeled_uv_{label}"] = -edge_values["modeled_pa"]
        result[f"measured_mean_flux_pa_{label}"] = mean_flux
        # advective_pa includes the scheme's effect already. Adding
        # numerical_pa again would double count the same transfer.
        result[f"measured_downward_pa_{label}"] = -mean_flux - uv
        result[f"computed_downward_pa_{label}"] = (
            edge_values["modeled_pa"] - edge_values["advective_pa"]
        )
        for key, value in edge_values.items():
            result[f"{key}_{label}"] = value
    return result


def compare(ref, root, window=inlet.WINDOW, *, points=False, band=None):
    if points and band is not None:
        raise ValueError("Choose measured points or a layer band")
    runs = {}
    for audit in inlet.compare(ref, root, window):
        name, mode = audit["case"], audit["mode"]
        if audit["dt_history"] != "matched":
            raise ValueError(f"{name}: mismatched donor and limited clocks")
        runs[name, mode] = audit["scalar_x"]
    clock = None
    for (name, mode), scalar_x in runs.items():
        directory = root / mode / name
        try:
            current, steps = history(directory)
            if clock is not None and current != clock:
                raise ValueError("Mismatched accepted time history between cases")
            clock = current
            if band is not None:
                lo, hi, means = band_means(directory, band, window)
            for time, y, mean in windows(directory, steps, window):
                for x, fields in mean.items():
                    common = dict(
                        case=name,
                        mode=mode,
                        first_time=time - window + 1,
                        last_time=time,
                        x=x,
                    )
                    if band is not None:
                        results = [
                            band_score(
                                ref.profiles[x], y, fields, lo, hi, means[time][x]
                            )
                        ]
                    else:
                        samples = sample(ref.profiles[x], y, fields)
                        results = samples if points else [summary(samples)]
                    for row in results:
                        if not all(map(math.isfinite, row.values())):
                            raise ValueError("Nonfinite shear diagnostic")
                        yield {**common, **row, "scalar_x": scalar_x}
        except (ValueError, ArithmeticError, csv.Error) as exc:
            raise ValueError(f"{directory}: {exc}") from exc


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("ref_dir", type=Path)
    parser.add_argument("root", type=Path)
    parser.add_argument(
        "--window",
        type=int,
        default=inlet.WINDOW,
        metavar="SECONDS",
        help="Positive integer dividing each run duration (default %(default)s)",
    )
    detail = parser.add_mutually_exclusive_group()
    detail.add_argument(
        "--points", action="store_true", help="Print each measured height"
    )
    detail.add_argument(
        "--band",
        nargs=2,
        type=float,
        metavar=("LOW", "HIGH"),
        help="Compare mean U and both edge stresses on a band bounded by two exact interior Y faces in every run",
    )
    args = parser.parse_args(argv)
    try:
        ref = backstep_reference.load(args.ref_dir)
        rows = list(
            compare(ref, args.root, args.window, points=args.points, band=args.band)
        )
    except (OSError, ValueError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
