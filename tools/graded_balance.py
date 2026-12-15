"""Check every accepted wake momentum balance from voxel_graded_backstep --balance.

Each row covers the full span between x0 and x1 from the floor to y. Times
are in seconds. Impulses are signed into the fluid. Divide by elapsed time
and horizontal area to get each mean contribution in Pa. The advective,
normal and pressure totals cover the two X sections only. Top shear combines
the molecular and modeled contributions. Top centered advection is an
alternative estimate and is excluded from closure. Positive top_v_m_s is up.
"""

import argparse
from array import array
import csv
from dataclasses import dataclass, field
import math
from pathlib import Path
import sys


METADATA = "x_per_h,downstream_h,dt_max,samples,nz,span_h,ny,height"
INLET = "j,y_low,y_high,u,v_high,k,omega"
BUDGETS = (
    "step,time,dt,attempts,div_max,momentum_cfl,scalar_cfl,inlet,outlet,"
    "net_rate,k_defect,omega_defect,work_residual"
)
BALANCE = (
    "step,time,dt,x0,x1,j,y,before_ns,after_ns,left_advective_ns,"
    "right_advective_ns,left_pressure_ns,right_pressure_ns,left_normal_ns,"
    "right_normal_ns,top_advection_ns,top_molecular_ns,top_modeled_ns,"
    "wall_ns,top_centered_ns,top_volume_m3,residual_ns"
)
INTEGERS = {
    "x_per_h",
    "downstream_h",
    "samples",
    "nz",
    "ny",
    "height",
    "j",
    "step",
    "attempts",
    "x0",
    "x1",
}
END_TERMS = ("advective", "pressure", "normal")
IMPULSES = tuple(
    f"{side}_{term}_ns" for term in END_TERMS for side in ("left", "right")
) + ("top_advection_ns", "top_molecular_ns", "top_modeled_ns", "wall_ns")
SUMMED = IMPULSES + ("top_centered_ns", "top_volume_m3")


def records(stream, header):
    columns = header.split(",")
    rows = csv.reader(stream, strict=True)
    source = Path(stream.name).name
    if next(rows, None) != columns:
        raise ValueError(f"Unexpected header in {source}")
    converters = [int if key in INTEGERS else float for key in columns]
    for fields in rows:
        try:
            values = [parse(s) for parse, s in zip(converters, fields, strict=True)]
            if not all(map(math.isfinite, values)):
                raise ValueError("Nonfinite value")
        except (ValueError, OverflowError) as exc:
            raise ValueError(f"Invalid {source} row at line {rows.line_num}") from exc
        yield dict(zip(columns, values))


def configuration(directory):
    # The physical balance needs no minimum coverage of experimental taps.
    # Accept even the driver's shortest and coarsest laminar controls.
    with (directory / "metadata.csv").open(newline="") as stream:
        rows = records(stream, METADATA)
        c = next(rows, None)
        if not c or next(rows, None) is not None:
            raise ValueError("Expected exactly one metadata row")
    if not (
        c["x_per_h"] > 0
        and c["downstream_h"] > 10
        and (4 + c["downstream_h"]) * c["x_per_h"] <= 256
        and 4 <= c["ny"] <= 256
        and 1 <= c["height"] <= c["ny"] - 2
        and (c["nz"] == 1 or 4 <= c["nz"] <= 256)
        and c["span_h"] / c["nz"] >= sys.float_info.min
        and c["dt_max"] >= sys.float_info.min
        and 1 <= c["samples"] < 2**32
        and c["samples"] / c["dt_max"] <= 2**32 - 1
    ):
        raise ValueError("Invalid mesh or timing in metadata.csv")

    faces = [0.0]
    inflow = []
    with (directory / "inlet.csv").open(newline="") as stream:
        for j, row in enumerate(records(stream, INLET)):
            lo, hi = row["y_low"], row["y_high"]
            u, v, k, omega = (row[key] for key in ("u", "v_high", "k", "omega"))
            if (
                j >= c["ny"]
                or row["j"] != j
                or lo != faces[-1]
                or (hi - lo) / 2 < sys.float_info.min
                or hi > 9
                or (hi == 9 and v != 0)
                or (j < c["height"] and (u, v, k, omega) != (0, 0, 1e-6, 10))
                or (u != 0 and u < sys.float_info.min)
                or (k != 0 and k < sys.float_info.min)
                or omega < sys.float_info.min
            ):
                raise ValueError(f"Invalid inlet at layer {j}")
            faces.append(hi)
            inflow.append((hi - lo) * u * c["span_h"])
    rate = math.fsum(inflow)
    if (
        len(faces) != c["ny"] + 1
        or faces[-1] != 9
        or faces[c["height"]] != 1
        or not 0 < rate < math.inf
    ):
        raise ValueError("Invalid inlet extent, step height or flow")
    return c, faces, rate


def close(a, b):
    # Match the driver's absolute plus relative budget tolerance in SI.
    return abs(a - b) <= 1e-10 * (1 + abs(b))


def clock(rows, c, rate):
    previous = 0.0
    sample = 1
    for step, row in enumerate(rows, 1):
        time, dt = row["time"], row["dt"]
        if (
            step != row["step"]
            or sample > c["samples"]
            or not previous < time <= sample
            or not sys.float_info.min <= dt <= c["dt_max"]
            or previous + dt <= previous
            or not math.isclose(previous + dt, time, rel_tol=1e-15)
            or not 1 <= row["attempts"] < 2**32
        ):
            raise ValueError(f"Invalid accepted clock at step {step}")
        if (
            not 0 <= row["div_max"] <= 1e-7
            or not 0 <= row["momentum_cfl"] <= 1
            or not 0 <= row["scalar_cfl"] <= 1
            or min(row["k_defect"], row["omega_defect"]) < 0
            or not close(row["inlet"], rate)
            or not close(row["outlet"], row["inlet"])
            or not close(row["net_rate"], row["outlet"] - row["inlet"])
        ):
            raise ValueError(f"Invalid budget at step {step}")
        yield step, time, dt
        previous = time
        if time == sample:
            sample += 1
    if previous != c["samples"]:
        raise ValueError("Incomplete accepted clock")


def step_rows(rows, step, time, dt, regions):
    block = {}
    for _ in regions:
        row = next(rows, None)
        if not row:
            raise ValueError(f"Missing balance at step {step}")
        if (
            row["step"] != step
            or not math.isclose(row["time"], time, rel_tol=1e-15)
            or not math.isclose(row["dt"], dt, rel_tol=1e-15)
        ):
            raise ValueError(f"Balance clock mismatch at step {step}")
        key = row["x0"], row["x1"], row["j"]
        if key in block or regions.get(key) != row["y"]:
            raise ValueError(f"Duplicate or invalid region at step {step}")
        block[key] = row
    # Each height reuses the same wall strip. The two X regions also
    # share a section, whose three impulses must cancel independently.
    for (x0, x1, j), row in block.items():
        if row["wall_ns"] != block[x0, x1, 1]["wall_ns"]:
            raise ValueError(f"Inconsistent wall at step {step}, x0={x0}, j={j}")
        if x0 == 4:
            neighbor = block[6, 10, j]
            for term in END_TERMS:
                if row[f"right_{term}_ns"] != -neighbor[f"left_{term}_ns"]:
                    raise ValueError(f"Unbalanced shared {term} at step {step}, j={j}")
    return block


@dataclass
class Window:
    before: float | None = None
    after: float | None = None
    max_residual: float = 0.0
    samples: dict = field(default_factory=lambda: {k: array("d") for k in SUMMED})

    def add(self, row):
        if self.before is None:
            self.before = row["before_ns"]
        self.after = row["after_ns"]
        storage = self.after - row["before_ns"]
        applied = math.fsum(row[name] for name in IMPULSES)
        residual = storage - applied
        # Independently sum all ten terms. The driver first groups pairs
        # at the X sections, so the two residuals can differ by a few ulps.
        if (
            not close(residual, 0)
            or not close(row["residual_ns"], 0)
            or abs(row["residual_ns"] - residual)
            > 8 * math.ulp(math.fsum(abs(row[name]) for name in IMPULSES))
        ):
            raise ValueError(
                f"Momentum imbalance at step {row['step']}, x0={row['x0']}, j={row['j']}"
            )
        self.max_residual = max(self.max_residual, abs(residual))
        for name, values in self.samples.items():
            values.append(row[name])

    def result(self, key, y, span, start, end, first, last):
        x0, x1, j = key
        area = (x1 - x0) * span
        measure = area * (end - start)
        if not 0 < measure < math.inf:
            raise ValueError("Invalid horizontal area or duration")
        total = {k: math.fsum(v) for k, v in self.samples.items()}
        volume = total.pop("top_volume_m3")
        total["storage_ns"] = self.after - self.before
        total["residual_ns"] = total["storage_ns"] - math.fsum(
            total[name] for name in IMPULSES
        )
        for term in END_TERMS:
            total[f"{term}_ns"] = total[f"left_{term}_ns"] + total[f"right_{term}_ns"]
        total["top_shear_ns"] = total["top_molecular_ns"] + total["top_modeled_ns"]
        result = dict(
            start_s=start,
            end_s=end,
            duration_s=end - start,
            first_step=first,
            last_step=last,
            steps=last - first + 1,
            x0=x0,
            x1=x1,
            j=j,
            y=y,
            span_h=span,
            area_m2=area,
            before_ns=self.before,
            after_ns=self.after,
            **total,
            top_volume_m3=volume,
            top_v_m_s=volume / measure,
            max_abs_residual_ns=self.max_residual,
        )
        result.update(
            {k.removesuffix("_ns") + "_pa": v / measure for k, v in total.items()}
        )
        if not all(map(math.isfinite, result.values())):
            raise ValueError("Nonfinite window totals")
        return result


def summarize(directory: Path, window: int | None = None) -> list[dict]:
    """Read one completed run, rejecting partial histories before publication."""
    c, faces, rate = configuration(directory)
    if window is None:
        window = c["samples"]
    if type(window) is not int or window <= 0 or c["samples"] % window:
        raise ValueError("Window must be a positive integer dividing the duration")
    regions = {
        (x0, x1, j): faces[j]
        for x0, x1 in ((4, 6), (6, 10))
        for j in range(1, c["height"] + 1)
    }
    results = []
    # Even a disturbed inlet starts with U = 0 below the lip. Without
    # this anchor an offset in both momentum columns would go undetected.
    previous = dict.fromkeys(regions, 0.0)
    current = {}
    start, first = 0, 1
    with (
        (directory / "budgets.csv").open(newline="") as budgets,
        (directory / "balance.csv").open(newline="") as balance,
    ):
        rows = records(balance, BALANCE)
        for step, time, dt in clock(records(budgets, BUDGETS), c, rate):
            if not current:
                current = {key: Window() for key in regions}
            for key, row in step_rows(rows, step, time, dt, regions).items():
                if previous[key] != row["before_ns"]:
                    raise ValueError(
                        f"Discontinuous storage at step {step}, region {key}"
                    )
                current[key].add(row)
                previous[key] = row["after_ns"]
            if time == start + window:
                for key, region in current.items():
                    results.append(
                        region.result(
                            key,
                            regions[key],
                            c["span_h"],
                            start,
                            start + window,
                            first,
                            step,
                        )
                    )
                current.clear()
                start += window
                first = step + 1
        if next(rows, None) is not None:
            raise ValueError("Extra balance rows after final step")
    return results


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("run_dir", type=Path)
    parser.add_argument(
        "--window",
        type=int,
        metavar="SECONDS",
        help="Whole seconds per window, dividing the run duration (default full run)",
    )
    args = parser.parse_args(argv)
    try:
        rows = summarize(args.run_dir, args.window)
    except (OSError, ValueError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
