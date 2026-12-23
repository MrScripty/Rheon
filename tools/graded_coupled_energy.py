"""Check every accepted quadratic interval and summarize signed work in joules.

Use a completed voxel_graded_backstep --qcr2000 directory. Checks include
the separate transport and budget histories. This driver always uses unit
density, no developed-end work and the step from y=0 to 1 m at x=0.
"""

import argparse
import csv
from itertools import tee
import math
from pathlib import Path
import sys

import graded_backstep_compare as graded
import graded_balance as balance
import graded_growth_compare as growth
import graded_transport_compare as transport

HEADER = (
    "step,time,dt,law,cells,limited_cells,min_scale,frozen_loss_j,absolute_work_j,"
    "initial_j,final_j,change_j,advection_j,predictor_inlet_j,predictor_divergence_j,"
    "predictor_increment_j,stress_inlet_j,correction_loss_j,stress_explicit_j,"
    "stress_implicit_loss_j,projection_inlet_j,projection_divergence_j,"
    "projection_loss_j,advection_residual_j,predictor_residual_j,stress_residual_j,"
    "projection_residual_j,residual_j,bulk_loss_j,molecular_bulk_loss_j,wall_loss_j,"
    "end_work_j,strain_production,k_production,omega_production"
)
KEYS = HEADER.split(",")
EDGE_FIELDS = ("limited_yz", "limited_xz", "limited_xy")
EDGE_HEADER = ",".join([*KEYS, *EDGE_FIELDS])
RESIDUALS = [name for name in KEYS if name.endswith("residual_j")]
POSITIVE = (
    "initial_j",
    "final_j",
    "absolute_work_j",
    "predictor_increment_j",
    "stress_implicit_loss_j",
    "projection_loss_j",
    "bulk_loss_j",
    "molecular_bulk_loss_j",
    "wall_loss_j",
    "strain_production",
    "k_production",
    "omega_production",
)


def read(raw, edge_counts=False):
    if raw[3] != "qcr2000":
        raise ValueError("Expected qcr2000 work history")
    values = [
        int(raw[0]),
        *graded.numbers(raw[1:3]),
        raw[3],
        int(raw[4]),
        int(raw[5]),
        *graded.numbers(raw[6 : len(KEYS)]),
    ]
    row = dict(zip(KEYS, values, strict=True))
    if edge_counts:
        for name, value in zip(EDGE_FIELDS, raw[len(KEYS) :], strict=True):
            n = int(value)
            if not 0 <= n <= row["cells"]:
                raise ValueError("Invalid limited shear row count")
            row[name] = n
    return row


def audit(r, cells, mass, work_residual):
    limited = r["limited_cells"]
    if (
        r["cells"] != cells
        or not 0 <= limited <= cells
        or not 0 <= r["min_scale"] <= 1
        or (limited == 0) != (r["min_scale"] == 1)
    ):
        raise ValueError("Inconsistent realizability limit")
    if any(r[k] < 0 for k in POSITIVE) or r["end_work_j"] != 0:
        raise ValueError("Invalid energy, loss, production or developed-end work")

    # This is an identity on frozen MAC rows. Keep finite-time splitting
    # work in the balance below, where it can have either sign.
    bulk = r["bulk_loss_j"]
    if abs(r["frozen_loss_j"]) > 1e-11 * r["absolute_work_j"] + 1e-14 * bulk:
        raise ValueError("Nonzero frozen commutator work")
    modeled = bulk - r["molecular_bulk_loss_j"]
    eps = 1e-11 * bulk
    if (
        abs(modeled - mass * r["strain_production"]) > eps
        or abs(work_residual) * mass > eps
        or mass * (r["k_production"] - r["strain_production"]) > eps
    ):
        raise ValueError("Inconsistent modeled loss or k production")
    terms = (
        r["advection_j"],
        r["predictor_inlet_j"],
        r["predictor_divergence_j"],
        r["predictor_increment_j"],
        r["stress_inlet_j"],
        -bulk,
        -r["wall_loss_j"],
        -r["correction_loss_j"],
        r["stress_explicit_j"],
        -r["stress_implicit_loss_j"],
        r["projection_inlet_j"],
        r["projection_divergence_j"],
        -r["projection_loss_j"],
    )
    error = math.fsum((r["change_j"], *(-x for x in terms)))
    scale = max(r["initial_j"], r["final_j"], math.fsum(map(abs, terms)))
    if (
        abs(error) > 1e-13 * scale
        or abs(r["final_j"] - r["initial_j"] - r["change_j"]) > 1e-14 * scale
        or max(abs(r[k]) for k in RESIDUALS) > 1e-13 * scale
        or abs(error - r["residual_j"]) > 1e-13 * math.fsum(map(abs, terms))
        or abs(r["residual_j"] - math.fsum(r[k] for k in RESIDUALS[:-1]))
        > 1e-14 * scale
    ):
        raise ValueError(f"Kinetic work does not close at step {r['step']}")


def check(directory):
    mesh, _, rate = balance.configuration(directory)
    cells = (
        mesh["x_per_h"]
        * mesh["nz"]
        * ((4 + mesh["downstream_h"]) * mesh["ny"] - 4 * mesh["height"])
    )
    mass = (32 + 9 * mesh["downstream_h"]) * mesh["span_h"]
    history = []
    with (
        (directory / "coupled.csv").open(newline="") as power,
        (directory / "budgets.csv").open(newline="") as clock,
        (directory / "transport.csv").open(newline="") as flux,
    ):
        # Retain the original cell-limited study format. Do not infer
        # zero limited edges when that diagnostic was never recorded.
        work = csv.reader(power, strict=True)
        columns = next(work, None)
        edge_counts = columns == EDGE_HEADER.split(",")
        if not edge_counts and columns != KEYS:
            raise ValueError("Unexpected coupled.csv header")
        header = EDGE_HEADER if edge_counts else HEADER
        budgets, residuals = tee(graded.table(clock, transport.BUDGET))
        transfers = graded.table(flux, transport.TRANSPORT)
        start = graded.record(transfers, transport.TRANSPORT)
        case = graded.Case(directory=directory, **mesh)
        amplitude = growth.inlet_amplitude(case)
        if amplitude:
            # A stationary spanwise inlet changes the initial U field even
            # without an added V,W disturbance. Check it against the actual
            # layer geometry and inlet mode before accepting a nonzero RMS.
            expected = growth.check_flux(case, rate, amplitude)
            growth.initial_state(case, iter([start]), expected)
        else:
            if start[2] not in ("donor", "limited"):
                raise ValueError("Unexpected initial transport record")
            transport.transport(iter([start]), start[2], 0, 0)
        for time in range(1, mesh["samples"] + 1):
            row = graded.record(transfers, transport.TRANSPORT)
            stop = int(row[0])
            first = len(history)
            if stop <= first or int(row[1]) != time or row[2:4] != start[2:4]:
                raise ValueError("Invalid transport sampling clock or run")
            transport.transport(iter([row]), start[2], stop, time)
            interval = transport.Interval()
            interval.budget(budgets, first, stop, time, mesh["dt_max"], rate)
            t = time - 1
            for step, dt in enumerate(interval.durations, first + 1):
                t += dt
                r = read(graded.record(work, header), edge_counts)
                if (r["step"], r["time"], r["dt"]) != (step, t, dt):
                    raise ValueError("Mismatched coupled and budget clocks")
                if history and r["initial_j"] != history[-1]["final_j"]:
                    raise ValueError("Discontinuous kinetic energy history")
                audit(r, cells, mass, float(next(residuals)[-1]))
                history.append(r)
            incoming, div, donor, inc, recon, mixing = graded.numbers(row[7:13])
            terms = (incoming, div, -donor, inc, recon, -mixing)
            net = math.fsum(r["advection_j"] for r in history[first:])
            if abs(net - math.fsum(terms)) > 1e-11 * math.fsum(map(abs, terms)):
                raise ValueError("Inconsistent advection work")
        if any(next(rows, None) is not None for rows in (work, budgets, transfers)):
            raise ValueError("Unexpected additional intervals")
    return history


def summary(rows):
    def total(name):
        return math.fsum(r[name] for r in rows)

    return dict(
        start_s=rows[0]["time"] - rows[0]["dt"],
        end_s=rows[-1]["time"],
        steps=len(rows),
        cells=rows[0]["cells"],
        min_scale=min(r["min_scale"] for r in rows),
        max_limited=max(r["limited_cells"] for r in rows),
        limited_intervals=sum(r["limited_cells"] > 0 for r in rows),
        **(
            {key: sum(r[key] for r in rows) for key in EDGE_FIELDS}
            if EDGE_FIELDS[0] in rows[0]
            else {}
        ),
        max_frozen_loss_j=max(abs(r["frozen_loss_j"]) for r in rows),
        max_residual_j=max(abs(r["residual_j"]) for r in rows),
        max_stage_residual_j=max(abs(r[k]) for r in rows for k in RESIDUALS[:-1]),
        signed_split_loss_j=total("correction_loss_j"),
        absolute_split_loss_j=math.fsum(abs(r["correction_loss_j"]) for r in rows),
        modeled_loss_j=math.fsum(
            r["bulk_loss_j"] - r["molecular_bulk_loss_j"] for r in rows
        ),
        bulk_loss_j=total("bulk_loss_j"),
        change_j=total("change_j"),
        strain_production=total("strain_production"),
        k_production=total("k_production"),
        omega_production=total("omega_production"),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("run", type=Path)
    args = parser.parse_args()
    try:
        row = summary(check(args.run))
        out = csv.DictWriter(sys.stdout, fieldnames=list(row), lineterminator="\n")
        out.writeheader()
        out.writerow(row)
    except (ValueError, ArithmeticError, OSError, csv.Error) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
