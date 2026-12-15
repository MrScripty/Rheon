"""Reproduce the matched lower wake study on one periodic plane.

Use the pinned Driver–Seegmiller directory as REFERENCE. --run takes a
voxel_graded_backstep binary and creates a new ROOT. --compare requires
completed runs and a local directory of pinned CFL3D results. It writes
sections.csv, measured.csv and slabs.csv into a new output directory.
The two slabs span 0.1 to 0.5 H and 0.5 to 1 H and exclude the unsampled
floor gap. The floor pressure proxy and measured u'² difference estimate
two contributions which the solver splits across modified pressure and
normal stress. CFL3D provides profiles only at the outer sections.
"""

import argparse
from concurrent.futures import ProcessPoolExecutor
import csv
from itertools import product
import math
from pathlib import Path
import subprocess

import backstep_cfl3d
import backstep_inlet
import backstep_sections
import backstep_wake
import graded_backstep_compare as graded
import graded_balance as balance
import graded_wake_sections as sections
from graded_wake_study import Run, schedule, write

INLETS = ("linear", "both", "roof", "transfer")
METHODS = ("donor", "limited")
WINDOW = 40
SECONDS = 120
DT_MAX = 0.03125
SLABS = ((0.1, 0.5), (0.5, 1.0))


def cases():
    for mode, inlet, below in product(METHODS, INLETS, (8, 20)):
        yield Run("plane", mode, f"{inlet}_x4_y{below}", 4, below)


def layers(run, reference):
    name = run.tag.split("_")[0]
    if name in ("linear", "both"):
        return run.grid(reference)
    if name not in ("roof", "transfer"):
        raise ValueError(f"Unknown inlet {name}")
    # Preserve the area under the two linear gap segments when raising
    # the ledge speed. Use the first and last measured U at the inlet.
    move = name == "transfer"
    roof_speed = 0.8
    if move:
        lo, hi = reference.profiles[-4][0], reference.profiles[-4][-1]
        roof_speed -= 0.7 * ((lo.y - 1) * lo.u) / ((9 - hi.y) * hi.u)
    return backstep_inlet.graded_inlet(
        reference,
        8,
        0.1,
        5,
        ledge=(0.1, 0.8) if move else None,
        roof=(0.1, roof_speed),
        max_below_dy=0.0625 if run.below == 20 else None,
    )


def inlet_file(root, run):
    return root / "inlet" / (run.tag + ".csv")


def run_case(root, binary, run):
    with (root / "logs" / f"{run.mode}_{run.tag}.log").open("xb") as log:
        subprocess.run(
            [
                binary,
                inlet_file(root, run),
                run.folder(root),
                str(run.x),
                str(run.outlet),
                str(DT_MAX),
                str(SECONDS),
                str(run.nz),
                "1",
                run.mode,
                "--balance",
                "--stations",
                "--clock",
                root / run.clock,
            ],
            stdout=log,
            stderr=subprocess.STDOUT,
            check=True,
        )


def prepare(root, reference):
    root.mkdir()
    (root / "inlet").mkdir()
    (root / "logs").mkdir()
    for mode in METHODS:
        (root / "plane" / mode).mkdir(parents=True)
    write(root / "clock.csv", ("step", "time", "dt"), schedule(False))
    for run in cases():
        if run.mode == METHODS[0]:
            write(
                inlet_file(root, run), graded.INLET.split(","), layers(run, reference)
            )


def check_clock(path, *, accepted):
    header = balance.BUDGETS if accepted else "step,time,dt"
    with path.open(newline="") as stream:
        rows = balance.records(stream, header)
        for expected in schedule(False):
            row = next(rows, None)
            if row is None or (row["step"], row["time"], row["dt"]) != expected:
                raise ValueError(f"Changed clock at step {expected[0]} in {path}")
            if accepted and row["attempts"] != 1:
                raise ValueError(f"Retry at step {expected[0]} in {path}")
        if next(rows, None) is not None:
            raise ValueError(f"Extra clock rows in {path}")


def check_inputs(root, run, reference):
    directory = run.folder(root)
    c = graded.metadata(directory)
    expected = layers(run, reference)
    if c != graded.Case(
        directory,
        run.x,
        run.outlet,
        DT_MAX,
        SECONDS,
        run.nz,
        1.0,
        len(expected),
        run.below,
    ):
        raise ValueError(f"Mesh or duration changed in {run.name}")
    # Both modes consumed the same file. Validate that file against
    # the planned knots, and the archived copy against the actual input.
    source = inlet_file(root, run)
    with source.open(newline="") as stream:
        actual = list(balance.records(stream, balance.INLET))
    if len(actual) != len(expected) or any(
        not math.isclose(value, target, rel_tol=1e-14, abs_tol=1e-15)
        for row, plan in zip(actual, expected, strict=True)
        for value, target in zip(row.values(), plan, strict=True)
    ):
        raise ValueError(f"Wrong planned inlet for {run.name}")
    if (directory / "inlet.csv").read_bytes() != source.read_bytes():
        raise ValueError(f"Inlet differs from shared input in {run.name}")
    check_clock(directory / "budgets.csv", accepted=True)
    return math.fsum((r["y_high"] - r["y_low"]) * r["u"] for r in actual)


def score(root, reference, run):
    try:
        wake = backstep_wake.load(reference)
        rate = check_inputs(root, run, wake.reference)
        rows = sections.summarize(run.folder(root), WINDOW, wake)
        for row in rows:
            if (row["case"], row["mode"], row["disturbance_m_s"], row["scalar_x"]) != (
                run.tag,
                run.mode,
                0.0,
                "donor",
            ):
                raise ValueError("Unexpected case, transport or disturbance")
            row.update(inlet=run.tag.split("_")[0], rate_m3_s=rate)
        return rows
    except (ValueError, ArithmeticError, csv.Error, OSError) as exc:
        raise ValueError(f"{run.name}: {exc}") from exc


def check_slab(row):
    # The wall load cancels between the cumulative regions. Independently
    # reassemble storage from the two X faces and both horizontal faces.
    applied = math.fsum(
        row["slab_" + key]
        for key in sections.SLAB
        if key not in ("storage_pa", "residual_pa")
    )
    residual = row["slab_storage_pa"] - applied
    if not (
        balance.close(residual, 0.0)
        and balance.close(residual, row["slab_residual_pa"])
    ):
        raise ValueError(
            f"Slab imbalance in {row['mode']}/{row['case']} at {row['end_s']} s, "
            f"x/H {row['x0']} to {row['x1']}, y/H {row['y0']} to {row['y1']}"
        )


def slab_rows(rows, measured):
    """Subtract balances above 0.1 H to isolate the upper slab.

    Velocity and U² integrals are additive in Y. The downstream change
    in shear refers to the upper face of each slab, not its integral.
    """
    by_position = {(r["x0"], r["x1"], r["y0"], r["y1"]): r for r in measured}
    if len(by_position) != len(measured):
        raise ValueError("Duplicate measured section")
    index = {
        (r["mode"], r["case"], r["end_s"], r["x0"], r["x1"], r["y"]): r for r in rows
    }
    expected = sum(
        (SECONDS // WINDOW) * len(backstep_sections.REACHES) * run.below
        for run in cases()
    )
    if len(index) != len(rows) or len(rows) != expected:
        raise ValueError("Duplicate or incomplete section results")
    for run, end, (a, b), (lo, hi) in product(
        cases(), range(WINDOW, SECONDS + 1, WINDOW), backstep_sections.REACHES, SLABS
    ):
        key = run.mode, run.tag, end, a, b
        try:
            top = index[key + (hi,)]
            base = index[key + (lo,)] if lo != sections.LOW else None
            reference = by_position[a, b, lo, hi]
        except KeyError as exc:
            raise ValueError(f"Missing slab boundary {exc}") from exc

        def change(name):
            return top[name] - (base[name] if base else 0.0)

        row = {
            k: top[k]
            for k in (
                "mode",
                "case",
                "inlet",
                "height",
                "rate_m3_s",
                "start_s",
                "end_s",
                "steps",
                "inlet_sha256",
                "clock_sha256",
                "station_shear_change_pa",
            )
        }
        row.update(reference)
        for field in (
            "delta_v_m_s",
            "delta_v_from_u_m_s",
            "delta_top_v_m_s",
            "axial_slab_pa",
        ):
            row[field] = change(field)
        for term in sections.SLAB:
            name = "slab_" + term
            row[name] = change(name)
        row["floor_pressure_slab_pa"] = top["floor_pressure_pa"] * (hi - lo) / hi
        row["observed_slab_top_advection_pa"] = (
            reference["observed_advection_pa"] - reference["observed_base_advection_pa"]
        )
        row["observed_slab_top_modeled_pa"] = (
            reference["observed_modeled_pa"] - reference["observed_base_modeled_pa"]
        )
        row["slab_pressure_normal_pa"] = row["slab_pressure_pa"] + row["slab_normal_pa"]
        row["observed_pressure_normal_proxy_pa"] = (
            reference["observed_floor_pressure_slab_pa"]
            + reference["observed_uu_slab_pa"]
        )
        check_slab(row)
        yield row


def publish(output, groups, measured):
    rows = [r for group in groups for r in group]
    if len({r["clock_sha256"] for r in rows}) != 1:
        raise ValueError("Accepted clocks differ")
    slabs = list(slab_rows(rows, measured))
    output.mkdir()
    for name, table in [("sections", rows), ("measured", measured), ("slabs", slabs)]:
        keys = tuple(table[0])
        write(output / (name + ".csv"), keys, ([r[key] for key in keys] for r in table))
    print(
        len(groups),
        "runs,",
        len(rows),
        "sections,",
        len(measured),
        "reference rows,",
        len(slabs),
        "matched slabs",
    )
    print("Flux checks", sum(group[0]["run_flux_checks"] for group in groups))
    print(
        "Maximum flux difference (m/s)", max(r["run_max_flux_error_m_s"] for r in rows)
    )
    print("Maximum step residual (N s)", max(r["max_abs_residual_ns"] for r in rows))
    print("Maximum slab residual (Pa)", max(abs(r["slab_residual_pa"]) for r in slabs))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("reference", type=Path)
    parser.add_argument("root", type=Path)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--run", type=Path, metavar="BINARY")
    action.add_argument("--compare", type=Path, metavar="OUTPUT")
    parser.add_argument("--cfl3d", type=Path, metavar="DIR")
    parser.add_argument("--jobs", type=int, default=1)
    args = parser.parse_args(argv)
    if args.jobs < 1:
        parser.error("Use a positive worker count")
    if args.compare and not args.cfl3d:
        parser.error("--compare requires --cfl3d DIR")
    if args.run and args.cfl3d:
        parser.error("--cfl3d applies only to --compare")
    root = args.root
    try:
        wake = backstep_wake.load(args.reference)
        runs = list(cases())
        with ProcessPoolExecutor(max_workers=min(args.jobs, len(runs))) as workers:
            if args.run:
                binary = args.run.resolve(strict=True)
                prepare(root, wake.reference)
                list(
                    workers.map(
                        run_case, [root] * len(runs), [binary] * len(runs), runs
                    )
                )
            else:
                if args.compare.exists():
                    raise FileExistsError(
                        f"Choose a new output directory: {args.compare}"
                    )
                check_clock(root / "clock.csv", accepted=False)
                measured = backstep_sections.sections(
                    wake, backstep_cfl3d.load(args.cfl3d)
                )
                groups = list(
                    workers.map(
                        score, [root] * len(runs), [args.reference] * len(runs), runs
                    )
                )
                publish(args.compare, groups, measured)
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
