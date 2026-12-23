"""Measure wake growth over x/H = 4, 5, 5.5 and 6 and verify the aggregate.

Run on a completed voxel_graded_backstep --balance --stations directory
covering at least two seconds. All impulses act on the fluid. Their mean
contributions in Pa cover the full floor-to-y region and every accepted dt.
At the last step of each integer second sample U, V, floor pressure and
modeled shear. The profile comparisons use means of these snapshots and
linear interpolation, with slab integrals starting at the lowest measured
height (0.1 H). delta_top_v_m_s instead uses the integrated volume through
the top. Each slab_*_pa term subtracts the cumulative contribution at 0.1 H
from that at the reported height. Interpolate the base linearly between mesh
faces. The zero-height limit has only molecular traction opposing the wall
load. Blank slab fields lie below the measured range. --reference adds the
pinned experimental comparisons.

The inlet digest covers inlet.csv bytes. The clock digest covers all accepted
(step, time, dt) triples as big-endian u64, f64, f64. This distinguishes
changes to intermediate dt values even with identical one-second snapshots.
"""

import argparse
from contextlib import ExitStack, closing
import csv
from hashlib import sha256
from itertools import pairwise, tee
import math
from pathlib import Path
import struct
import sys

import backstep_sections
import backstep_wake
from backstep_compare import sampler
from backstep_inlet import slab_mean
import graded_backstep_compare as graded
import graded_balance as balance
from graded_balance_flux import flux_errors, SECTIONS
import graded_shear_compare as shear
import graded_transport_compare as transport

POSITIONS = (4, 5, 5.5, 6)
SLAB = (
    "advective_pa",
    "pressure_pa",
    "normal_pa",
    "storage_pa",
    "top_advection_pa",
    "top_modeled_pa",
    "top_molecular_pa",
    "residual_pa",
)
PARTS = tuple(pairwise(POSITIONS))
WHOLE = (POSITIONS[0], POSITIONS[-1])
LOW = backstep_wake.HEIGHTS[0]
ADDITIVE = (
    "before_ns",
    "after_ns",
    "top_advection_ns",
    "top_molecular_ns",
    "top_modeled_ns",
    "wall_ns",
    "top_centered_ns",
    "top_volume_m3",
)


def partitions(rows, step, time, dt, regions, aggregate):
    """Check every accepted interval before differencing the two end loads."""
    # Legacy balance.csv restricts x0/x1 to integer H. stations.csv uses
    # the same column order but accepts the intermediate half step.
    parts = {}
    columns = balance.BALANCE.split(",")
    for key, y in regions.items():
        x0, x1, j = key
        raw = graded.record(rows, balance.BALANCE)
        fields = graded.numbers(raw)
        location = f"step {step}, region {key}"
        if int(raw[0]) != step or fields[1:3] != (time, dt):
            raise ValueError(f"Station clock mismatch at {location}")
        if int(raw[5]) != j or fields[3:7] != (x0, x1, j, y):
            raise ValueError(f"Invalid station coordinates at {location}")
        row = dict(zip(columns, fields, strict=True))
        row.update(step=step, x0=x0, x1=x1, j=j)
        parts[key] = row
        if row["wall_ns"] != parts[x0, x1, 1]["wall_ns"]:
            raise ValueError(f"Inconsistent station wall at {location}")
        if x1 != WHOLE[1]:
            continue
        whole = aggregate[WHOLE + (j,)]
        pieces = [parts[a, b, j] for a, b in PARTS]
        for term in balance.END_TERMS:
            left, right = f"left_{term}_ns", f"right_{term}_ns"
            if (
                whole[left] != pieces[0][left]
                or whole[right] != pieces[-1][right]
                or any(a[right] != -b[left] for a, b in pairwise(pieces))
            ):
                raise ValueError(f"Unbalanced {term} at step {step}, j={j}")
        for field in ADDITIVE:
            values = [part[field] for part in pieces]
            # The split changes a compensated sum and two boundary weights.
            # Scale by all terms, including cancellation near zero.
            tolerance = 16 * math.ulp(math.fsum(map(abs, values)))
            if abs(whole[field] - math.fsum(values)) > tolerance:
                raise ValueError(f"Nonadditive {field} at step {step}, j={j}")
    return parts


def snapshot(inputs, faces, centres, step, time):
    """Match the four historical and two new profile stations to the same step."""
    saved_step, saved_time, fields = next(inputs["base"])
    if (saved_step, saved_time) != (step, time):
        raise ValueError(f"Snapshot clock mismatch at step {step}")
    profiles = inputs["station_profiles"]
    for x in POSITIONS[1:-1]:
        fields["u", x], fields["v", x] = [], []
        for j, y in enumerate(centres):
            r = graded.record(profiles, graded.PROFILES)
            if (int(r[0]), float(r[1]), float(r[2]), int(r[3]), float(r[4])) != (
                step,
                time,
                x,
                j,
                y,
            ):
                raise ValueError(f"Invalid station profile at t={time}, x={x}, j={j}")
            u, v = graded.numbers(r[5:])
            fields["u", x].append(u)
            fields["v", x].append(v)
    for name, stations in (
        ("shear", graded.STATIONS),
        ("station_shear", POSITIONS[1:-1]),
    ):
        for x in stations:
            fields["modeled", x] = [
                shear.edge(inputs[name], step, time, x, j, y)[
                    shear.FIELDS.index("modeled_pa")
                ]
                for j, y in enumerate(faces[1:-1], 1)
            ]
    return fields


def average(mean, sample, count):
    if count == 1:
        # The next interval's volume check still needs the instantaneous U.
        return {k: v.copy() for k, v in sample.items()}
    for key, values in sample.items():
        for i, value in enumerate(values):
            mean[key][i] += (value - mean[key][i]) / count
    return mean


def open_inputs(stack, case, centres):
    def table(name, header):
        stream = stack.enter_context((case.directory / f"{name}.csv").open(newline=""))
        return graded.table(stream, header)

    return dict(
        base=stack.enter_context(closing(graded.snapshots(case, centres))),
        station_profiles=table("station_profiles", graded.PROFILES),
        station_shear=table("station_shear", shear.SHEAR),
        shear=table("shear", shear.SHEAR),
        transport=table("transport", transport.TRANSPORT),
        stations=table("stations", balance.BALANCE),
    )


def identity(directory, rows):
    initial = graded.record(rows, transport.TRANSPORT)
    mode = initial[2]
    if mode not in ("donor", "limited"):
        raise ValueError("Invalid momentum transport mode")
    disturbance, _, _ = transport.transport(iter([initial]), mode, 0, 0)
    if not (directory / "scalar_transport.csv").is_file():
        raise ValueError("Missing scalar_transport.csv for stations run")
    return dict(
        case=directory.resolve().name,
        mode=mode,
        scalar_x=transport.scalar_method(directory),
        disturbance_m_s=disturbance,
        inlet_sha256=sha256((directory / "inlet.csv").read_bytes()).hexdigest(),
    )


def compare(rows, case, faces, centres, mean, wake):
    """Keep sampled products separate from the impulses used for closure."""
    floor = sampler([(case.x(i), p) for i, p in enumerate(mean["p_low"])])
    traces = {
        (key, x): sampler(list(zip(centres, mean[key, x], strict=True)))
        for key in ("u", "v")
        for x in POSITIONS
    }
    for a, b in (*PARTS, WHOLE):
        # At zero height only the molecular traction on top remains,
        # opposing the no-slip floor. Above the first face the floor
        # cancels identically between the two cumulative regions.
        base = {}
        for term in (*SLAB, "top_v_m_s"):
            floor_value = (
                -rows[a, b, 1]["wall_pa"] if term == "top_molecular_pa" else 0.0
            )
            base[term] = sampler(
                [(0, floor_value)]
                + [(faces[j], rows[a, b, j][term]) for j in range(1, case.height + 1)]
            )(LOW)
        stations = [x for x in POSITIONS if a <= x <= b]
        for j in range(1, case.height + 1):
            y = faces[j]
            row = rows[a, b, j]
            left, right = (mean["modeled", x][j - 1] for x in (a, b))
            extra = dict(
                floor_pressure_pa=(floor(a) - floor(b)) * y / (b - a),
                left_u=traces["u", a](y),
                left_v=traces["v", a](y),
                right_u=traces["u", b](y),
                right_v=traces["v", b](y),
                left_modeled_pa=left,
                right_modeled_pa=right,
                station_shear_change_pa=right - left,
                delta_v_m_s=None,
                delta_v_from_u_m_s=None,
                axial_slab_pa=None,
                delta_top_v_m_s=None,
            )
            for term in SLAB:
                extra[f"slab_{term}"] = row[term] - base[term] if y >= LOW else None
            if y >= LOW:
                (ul, ul2), (ur, ur2) = [
                    backstep_sections.velocity_integrals(
                        list(zip(centres, mean["u", x], strict=True)), LOW, y
                    )
                    for x in (a, b)
                ]
                extra.update(
                    delta_v_m_s=slab_mean(
                        lambda x: traces["v", x](y) - traces["v", x](LOW), stations
                    ),
                    delta_v_from_u_m_s=(ul - ur) / (b - a),
                    axial_slab_pa=(ul2 - ur2) / (b - a),
                    delta_top_v_m_s=row["top_v_m_s"] - base["top_v_m_s"],
                )
            observed = backstep_sections.mean(wake, a, b, y) if wake is not None else {}
            result = dict(**row, **extra, **observed)
            if not all(v is None or math.isfinite(v) for v in result.values()):
                raise ValueError("Nonfinite section comparison")
            yield result


def summarize(directory, window=40, wake=None):
    """Publish rows only after validating the entire run, including unused times."""
    c, faces, rate = balance.configuration(directory)
    if type(window) is not int or window <= 0 or c["samples"] % window:
        raise ValueError("Window must be a positive integer dividing the duration")
    if c["samples"] < 2 or c["x_per_h"] % 2:
        raise ValueError("Need even X_PER_H and at least two simulated seconds")
    case = graded.Case(directory=directory, **c)
    centres = [(a + b) * 0.5 for a, b in pairwise(faces)]
    if centres[0] > LOW:
        raise ValueError("Profile does not cover the lowest measured height")

    def regions(pairs):
        return {
            (a, b, j): faces[j] for a, b in pairs for j in range(1, case.height + 1)
        }

    parents, parts = regions(SECTIONS), regions(PARTS)
    heights = parents | parts
    previous = dict.fromkeys(heights, 0.0)
    current = {}
    first, start = 1, 0
    elapsed = sha256()
    check_count = 0
    max_error = 0.0
    saved = mean = None
    results = []
    with ExitStack() as stack:
        inputs = open_inputs(stack, case, centres)
        metadata = identity(directory, inputs["transport"])
        budgets = stack.enter_context((directory / "budgets.csv").open(newline=""))
        whole = stack.enter_context((directory / "balance.csv").open(newline=""))
        rows = balance.records(whole, balance.BALANCE)
        schedule, diagnostics = tee(balance.records(budgets, balance.BUDGETS))
        steps = balance.clock(schedule, c, rate)
        for (step, time, dt), budget in zip(steps, diagnostics, strict=True):
            elapsed.update(struct.pack(">Qdd", step, time, dt))
            if not current:
                current = {key: balance.Window() for key in heights}
            block = balance.step_rows(rows, step, time, dt, parents)
            block.update(partitions(inputs["stations"], step, time, dt, parts, block))
            for key, row in block.items():
                if previous[key] != row["before_ns"]:
                    raise ValueError(
                        f"Discontinuous storage at step {step}, region {key}"
                    )
                current[key].add(row)
                previous[key] = row["after_ns"]
            if saved is not None:
                u, divergence = saved
                for error in flux_errors(
                    block, u, faces, case.span_h, divergence, case.nz
                ):
                    check_count += 1
                    max_error = max(max_error, error)
                saved = None
            if time.is_integer():
                amplitude, _, _ = transport.transport(
                    inputs["transport"], metadata["mode"], step, time
                )
                if amplitude != metadata["disturbance_m_s"]:
                    raise ValueError(f"Disturbance mismatch at step {step}")
                fields = snapshot(inputs, faces, centres, step, time)
                saved = {x: fields["u", x] for x in (*POSITIONS, 10)}, budget["div_max"]
                mean = average(mean, fields, int(time) - start)
            if time == start + window:
                totals = {
                    key: item.result(
                        key,
                        heights[key],
                        case.span_h,
                        start,
                        start + window,
                        first,
                        step,
                    )
                    for key, item in current.items()
                }
                results.extend(compare(totals, case, faces, centres, mean, wake))
                current.clear()
                first, start = step + 1, start + window
        for name, source in dict(balance=rows, **inputs).items():
            if next(source, None) is not None:
                raise ValueError(f"Extra {name} rows after final step")
    for row in results:
        row.update(
            c,
            **metadata,
            clock_sha256=elapsed.hexdigest(),
            run_flux_checks=check_count,
            run_max_flux_error_m_s=max_error,
        )
    return results


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("directory", type=Path)
    parser.add_argument(
        "--window",
        type=int,
        default=40,
        metavar="SECONDS",
        help="Positive whole seconds dividing the run duration (default 40)",
    )
    parser.add_argument(
        "--reference",
        type=Path,
        metavar="DIR",
        help="Pinned Driver–Seegmiller measurement directory",
    )
    args = parser.parse_args(argv)
    try:
        wake = backstep_wake.load(args.reference) if args.reference else None
        rows = summarize(args.directory, args.window, wake)
    except (OSError, ValueError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
