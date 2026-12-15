"""Compare matched linear and coupled QCR2000 graded backward-step histories.

Use the pinned experiment and two completed 120 s --growth directories.
The two runs must have the same growth scenario and every accepted time
step must match. Directory names are arbitrary. The nonlinear run also
requires a checked coupled.csv history.

Average the fields at integer seconds in (start_s, end_s] before scoring.
The wall scores and u_rms, v_rms use the historical graded coverage.
Reattachment in H is blank if unresolved. Pressure coefficients use the
same lower-wall datum at x/H = 11 for both walls. Growth scores use 179
measured locations through x/H = 6. Matched shear uses just the 119
locations in the independent quadratic stress comparison. Positive shear
transfers X momentum downwards. Use the applied modeled edge stress in Pa,
including any nonlinear correction, throughout. The combined shear also
includes the negative resolved covariance from the same samples.
"""

import argparse
import csv
import math
from pathlib import Path
import sys

import backstep_growth as growth
import backstep_reference
import graded_backstep_compare as graded
import graded_coupled_energy
import graded_growth_compare as profiles
import graded_growth_study as study
import graded_quadratic_study as frozen
import graded_transport_compare as transport

WINDOW = 40
RUN_FIELDS = (
    "case",
    "law",
    "mode",
    "x_per_h",
    "height",
    "nz",
    "clock_sha256",
    "start_s",
    "end_s",
    "first_step",
    "last_step",
    "steps",
    "div_max",
    "work_residual_max",
    "momentum_cfl_max",
    "scalar_cfl_max",
    "net_rate_max_m3_s",
    "k_defect_max",
    "omega_defect_max",
)


def scenario(rows):
    """Identify the run by physical inputs and clock, independent of its label."""
    first = rows[0]
    for run in study.scenarios():
        if (
            run.mode == first["mode"]
            and run.x == first["x_per_h"]
            and run.height == first["height"]
            and run.nz == first["nz"]
            and run.seed / 100 == first["disturbance_m_s"]
            and run.amplitude / 100 == first["inlet_amplitude"]
            and run.vortex_hz
            == (first["vortex_frequency_hz"] if first["vortex_amplitude_m_s"] else None)
            and study.clock_digest(run.half) == first["clock_sha256"]
        ):
            study.check_run(run, [dict(row, case=run.name) for row in rows])
            return run
    raise ValueError("Unrecognized growth case or accepted clock")


def wall_windows(case, reference, centres):
    """Pool each historical profile by its number of covered measurements."""
    mean = None
    for step, time, fields in graded.snapshots(case, centres):
        n = (time - 1) % WINDOW + 1
        mean = profiles.average(mean, fields, n)
        if n == WINDOW:
            scores = graded.scores(reference, case, centres, mean)
            x = scores["reattachment"]
            scores.update(
                measured_reattachment=backstep_reference.REATTACHMENT,
                reattachment_error=x - backstep_reference.REATTACHMENT
                if x is not None
                else None,
                u_rms=transport.pooled(scores, "u"),
                v_rms=transport.pooled(scores, "v"),
            )
            yield step, time, scores


def pooled(points):
    def rms(rows, predicted, observed):
        residuals = (r[predicted] - r[observed] for r in rows)
        return math.hypot(*residuals) / math.sqrt(len(rows))

    matched = [
        p for p in points if p["x"] in frozen.STATIONS and p["y"] in frozen.HEIGHTS
    ]
    return dict(
        growth_count=len(points),
        growth_u_rmse=rms(points, "u", "measured_u"),
        growth_v_rmse=rms(points, "v", "measured_v"),
        growth_shear_rmse_pa=rms(points, "modeled_pa", "measured_shear_pa"),
        combined_shear_rmse_pa=rms(points, "combined_shear_pa", "measured_shear_pa"),
        matched_count=len(matched),
        matched_shear_rmse_pa=rms(matched, "modeled_pa", "measured_shear_pa"),
    )


def score(directory, reference, measured, *, coupled_steps=None):
    case = graded.metadata(directory)
    if case.samples != 120:
        raise ValueError("Expected 120 s of snapshots")
    centres, layers = transport.inlet(case)
    if layers != study.inlet(reference, case.height):
        raise ValueError("Unexpected graded inlet geometry or profile")
    stations, points = profiles.compare(
        directory, measured, WINDOW, coupled_steps=coupled_steps
    )
    run = scenario(stations)
    law = "linear" if coupled_steps is None else "qcr2000"
    for group in (stations, points):
        for row in group:
            row.update(case=run.name, law=law)
    summaries = []
    for step, end, walls in wall_windows(case, reference, centres):
        group = [p for p in points if p["end_s"] == end]
        if step != group[0]["last_step"]:
            raise ValueError(f"Wall and growth clocks disagree at t={end}")
        # Retain the accepted budget extrema and run identity shared by all stations.
        common = {key: group[0][key] for key in RUN_FIELDS}
        row = dict(**common, **walls, **pooled(group))
        if not all(math.isfinite(v) for v in row.values() if isinstance(v, float)):
            raise ValueError("Nonfinite coupled comparison")
        summaries.append(row)
    return summaries, stations, points


def check_pair(base, trial):
    # The canonical name identifies a checked scenario, independent of the paths.
    if base["clock_sha256"] != trial["clock_sha256"]:
        raise ValueError("Mismatched accepted time histories")
    if base["case"] != trial["case"]:
        raise ValueError("Mismatched growth scenarios")


def compare(reference, linear, coupled):
    """Return summary, station and profile rows with one entry per stress law."""
    ref = backstep_reference.load(reference)
    measured = growth.load(reference)
    base = score(Path(linear), ref, measured)
    checked = graded_coupled_energy.check(Path(coupled))
    trial = score(Path(coupled), ref, measured, coupled_steps=checked)
    check_pair(base[0][0], trial[0][0])
    return tuple(a + b for a, b in zip(base, trial, strict=True))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("reference", type=Path)
    parser.add_argument("linear", type=Path)
    parser.add_argument("coupled", type=Path)
    detail = parser.add_mutually_exclusive_group()
    detail.add_argument(
        "--stations", action="store_true", help="Write per-station scores"
    )
    detail.add_argument(
        "--points", action="store_true", help="Write each matched height"
    )
    args = parser.parse_args(argv)
    try:
        summaries, stations, points = compare(args.reference, args.linear, args.coupled)
    except (OSError, ValueError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))
    rows = points if args.points else stations if args.stations else summaries
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
