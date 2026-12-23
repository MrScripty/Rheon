"""Compare a complete graded --growth history to Driver–Seegmiller profiles.

Average integer-second snapshots over (start_s, end_s], retaining the
span-mean applied stresses and convective fluxes. Interpolate the means
linearly in Y, using cell centres for U,V and interior XY edges for shear.
No wall or solid value is supplied at the step. Only the covered heights
in the pinned experiment enter the velocity, shear and growth comparisons.

The benchmark uses unit density and reference speed. Positive modeled_pa
transfers X momentum down, positive advective_pa up. For comparison with
the experimental mean product, mean_advection_pa is -U*V. The actual
downward flux excluding molecular shear is modeled_pa - advective_pa.
It already includes numerical_pa (centered_pa - advective_pa). These
sampled fluxes are distinct from cumulative accepted-interval impulses.

For linear runs modeled_pa averages local eddy viscosity times strain.
Coupled runs also include the signed nonlinear correction. nu_eff_m2_s
is the mean edge viscosity including molecular viscosity. du_dy_s and
dv_dx_s refer to the gradients used by the solver at this edge. Multiplying
their sum by the mean eddy viscosity can lose correlations. The separate
combined_shear_pa adds the negative resolved U,V covariance at matched
heights to modeled_pa. combined_total_pa adds the mean downward advection
to this estimate. Keep both estimates separate from the applied transport.
"""

import argparse
from contextlib import ExitStack, closing
import csv
from hashlib import sha256
from itertools import pairwise
import math
from pathlib import Path
import struct
import sys

import backstep_growth as growth
from backstep_compare import sampler
from backstep_reference import RE_H
import graded_backstep_compare as graded
import graded_balance as balance
import graded_growth_span
import graded_shear_compare as shear
import graded_transport_compare as transport
from graded_wake_sections import average

FLUX = (
    "area_m2,volume_m3_s,mass_kg_s,momentum_x_n,turbulent_energy_w,"
    "omega_m3_s2,displacement_m,momentum_thickness_m"
)
EDGE_FIELDS = (*shear.FIELDS, "numerical_pa")


def inlet_amplitude(case):
    path = case.directory / "inlet_mode.csv"
    if not path.exists():
        return 0.0
    if case.nz == 1:
        raise ValueError("Span modulation requires multiple planes")
    header = "amplitude,k,factor"
    with path.open(newline="") as stream:
        rows = graded.table(stream, header)
        for k in range(case.nz):
            a, index, factor = graded.record(rows, header)
            if k == 0:
                amplitude = float(a)
            expected = 1 + amplitude * math.cos(math.tau * k / case.nz)
            if (
                not 0 < amplitude < 1
                or float(a) != amplitude
                or int(index) != k
                or not math.isclose(
                    float(factor), expected, rel_tol=2e-15, abs_tol=1e-15
                )
            ):
                raise ValueError(f"Invalid inlet mode at span index {k}")
        if next(rows, None) is not None:
            raise ValueError("Extra inlet_mode.csv rows")
    return amplitude


VORTEX = "step,time,dt,amplitude_m_s,frequency_hz,sine,cosine"


def vortex_settings(case, last_step, clock):
    """Independently integrate the traveling phase on the accepted clock."""
    path = case.directory / "inlet_vortex.csv"
    if not path.exists():
        return 0.0, 0.0
    if case.nz < 4:
        raise ValueError("Inlet vortex requires at least four planes")
    digest = sha256()
    start = 0.0
    with path.open(newline="") as stream:
        rows = graded.table(stream, VORTEX)
        for i in range(1, last_step + 1):
            raw = graded.record(rows, VORTEX)
            end, dt, a, f, sine, cosine = graded.numbers(raw[1:])
            if i == 1:
                settings = a, f
            if (
                int(raw[0]) != i
                or a < sys.float_info.min
                or (f != 0 and f < sys.float_info.min)
                or settings != (a, f)
                or start + dt != end
                or not end > start
                or dt < sys.float_info.min
            ):
                raise ValueError(f"Invalid vortex settings or clock at step {i}")
            omega = math.tau * f
            width = omega * dt
            if width < 0.01:
                # Avoid cancellation of nearly equal endpoint values.
                phase = omega * (start + dt / 2)
                scale = 1 - width**2 / 24 + width**4 / 1920
                s, c = scale * math.sin(phase), scale * math.cos(phase)
            else:
                s = (math.cos(omega * start) - math.cos(omega * end)) / width
                c = (math.sin(omega * end) - math.sin(omega * start)) / width
            if math.hypot(sine - s, cosine - c) > 1e-11:
                raise ValueError(f"Invalid vortex phase at step {i}")
            digest.update(struct.pack(">Qdd", i, end, dt))
            start = end
        if next(rows, None) is not None or digest.hexdigest() != clock:
            raise ValueError("Vortex history does not match the accepted clock")
    return settings


def check_flux(case, rate, amplitude):
    """Independently integrate the wet part of inlet.csv, per unit density."""
    with (case.directory / "inlet.csv").open(newline="") as stream:
        wet = list(balance.records(stream, balance.INLET))[case.height :]
    # The equally spaced periodic planes (NZ >= 4) integrate the first
    # and second cosine harmonics exactly. The span-mean speed is unchanged,
    # while U² gains U_mean² A²/2. Keep signed deficits near unit speed.
    variance = amplitude**2 / 2
    panels = []
    for r in wet:
        dy = r["y_high"] - r["y_low"]
        u = r["u"]
        volume = case.span_h * dy * u
        panels.append(
            (
                volume * u * (1 + variance),
                volume * r["k"],
                volume * r["omega"],
                dy * (1 - u),
                dy * u * (1 - u - variance * u),
            )
        )
    expected = (8 * case.span_h, rate, rate, *map(math.fsum, zip(*panels, strict=True)))
    with (case.directory / "inlet_flux.csv").open(newline="") as stream:
        rows = balance.records(stream, FLUX)
        row = next(rows, None)
        if (
            row is None
            or next(rows, None) is not None
            or not all(
                math.isclose(v, target, rel_tol=1e-12, abs_tol=1e-13)
                for v, target in zip(row.values(), expected, strict=True)
            )
        ):
            raise ValueError("Inlet fluxes do not match wet inlet panels")
    # At t=0 the downstream flow repeats the prescribed U. wake_rms
    # averages over a 2 H height and the cosine has mean square 1/2.
    integral = math.fsum(
        (min(r["y_high"], 2) - r["y_low"]) * r["u"] ** 2 for r in wet if r["y_low"] < 2
    )
    return amplitude * math.sqrt(integral / 4)


def initial_state(case, rows, expected_u):
    """The persistent inlet can seed U fluctuations without a V,W disturbance."""
    first = graded.record(rows, transport.TRANSPORT)
    mode = first[2]
    disturbance, *totals, u, v, w, wake = graded.numbers(first[3:])
    if (
        int(first[0]) != 0
        or float(first[1]) != 0
        or mode not in ("donor", "limited")
        or (disturbance != 0 and (case.nz == 1 or disturbance < sys.float_info.min))
        or any(totals)
        or min(u, v, w, wake) < 0
        or not math.isclose(u, expected_u, rel_tol=1e-11, abs_tol=1e-14)
        or (disturbance == 0 and max(v, w) > 1e-12)
        or not math.isclose(math.hypot(u, v, w), wake, rel_tol=1e-10)
    ):
        raise ValueError("Invalid initial transport or spanwise fluctuations")
    folder = case.directory
    if not (folder / "scalar_transport.csv").is_file():
        raise ValueError("Missing scalar_transport.csv for growth run")
    return dict(
        case=folder.resolve().name,
        mode=mode,
        scalar_x=transport.scalar_method(folder),
        disturbance_m_s=disturbance,
        initial_u_rms_m_s=u,
        initial_v_rms_m_s=v,
        initial_w_rms_m_s=w,
        initial_wake_rms_m_s=wake,
        inlet_sha256=sha256((folder / "inlet.csv").read_bytes()).hexdigest(),
    )


def profiles(rows, step, time, x, centres, start):
    u, v = [], []
    for j, y in enumerate(centres[start:], start):
        raw = graded.record(rows, graded.PROFILES)
        if (int(raw[0]), float(raw[1]), float(raw[2]), int(raw[3]), float(raw[4])) != (
            step,
            time,
            x,
            j,
            y,
        ):
            raise ValueError(f"Invalid growth profile at t={time}, x={x}, j={j}")
        a, b = graded.numbers(raw[5:])
        u.append(a)
        v.append(b)
    return u, v


def edges(rows, case, step, time, x, faces, start, coupled):
    values = []
    for j, y in enumerate(faces[start + 1 : -1], start + 1):
        fields = shear.edge(rows, step, time, x, j, y)
        du, dv, nu_t, _, modeled, *_ = fields
        # Only one-plane linear stress is the product of these means.
        # shear.edge checks molecular and total stresses for every law.
        if (
            not coupled
            and case.nz == 1
            and not math.isclose(
                modeled, nu_t * (du + dv), rel_tol=1e-11, abs_tol=1e-14
            )
        ):
            raise ValueError(
                f"Invalid single-plane modeled shear at t={time}, x={x}, j={j}"
            )
        values.append(fields)
    return values


def snapshot(inputs, case, step, time, legacy, centres, faces, coupled):
    previous = {
        x: edges(inputs["shear"], case, step, time, x, faces, 0, coupled)
        for x in graded.STATIONS
    }
    fields = {}
    for x in growth.STATIONS:
        start = case.height if x == 0 else 0
        u, v = profiles(inputs["growth_profiles"], step, time, x, centres, start)
        values = edges(
            inputs["growth_shear"], case, step, time, x, faces, start, coupled
        )
        if x in previous:
            if (u, v) != (legacy["u", x], legacy["v", x]):
                raise ValueError(
                    f"Growth profile disagrees with profiles.csv at t={time}, x={x}"
                )
            if values != previous[x]:
                raise ValueError(
                    f"Growth stresses disagree with shear.csv at t={time}, x={x}"
                )
        fields["u", x], fields["v", x] = u, v
        for name, column in zip(EDGE_FIELDS, zip(*values, strict=True), strict=True):
            fields[name, x] = list(column)
    return fields


def sample(measured, case, x, centres, faces, mean):
    start = case.height if x == 0 else 0
    positions = centres[start:]
    boundaries = faces[start + 1 : -1]
    velocity = {
        name: sampler(list(zip(positions, mean[name, x], strict=True)))
        for name in ("u", "v")
    }
    stress = {
        name: sampler(list(zip(boundaries, mean[name, x], strict=True)))
        for name in EDGE_FIELDS
    }
    for y, observed_u, observed_v, observed_shear in measured:
        u, v = velocity["u"](y), velocity["v"](y)
        fields = {name: trace(y) for name, trace in stress.items()}
        modeled = fields["modeled_pa"]
        yield dict(
            y=y,
            measured_u=observed_u,
            measured_v=observed_v,
            measured_uv=-observed_shear,
            measured_shear_pa=observed_shear,
            measured_advection_pa=-observed_u * observed_v,
            measured_total_pa=observed_shear - observed_u * observed_v,
            u=u,
            v=v,
            modeled_uv=-modeled,
            mean_advection_pa=-u * v,
            mean_total_pa=modeled - u * v,
            computed_downward_pa=modeled - fields["advective_pa"],
            nu_eff_m2_s=fields["nu_t_m2_s"] + 1 / RE_H,
            **fields,
        )


def summary(measured, rows):
    def rms(key, observed=None):
        errors = (row[key] - (row[observed] if observed else 0.0) for row in rows)
        return math.hypot(*errors) / math.sqrt(len(rows))

    actual = tuple((r["y"], r["u"], r["v"], r["modeled_pa"]) for r in rows)
    result = {"measured_" + k: v for k, v in growth.metrics(measured).items()}
    result.update(growth.metrics(actual))
    result.update(
        count=len(rows),
        u_rmse=rms("u", "measured_u"),
        v_rmse=rms("v", "measured_v"),
        shear_rmse_pa=rms("modeled_pa", "measured_shear_pa"),
        mean_advection_rmse_pa=rms("mean_advection_pa", "measured_advection_pa"),
        mean_total_rmse_pa=rms("mean_total_pa", "measured_total_pa"),
        computed_downward_rmse_pa=rms("computed_downward_pa", "measured_total_pa"),
        numerical_rms_pa=rms("numerical_pa"),
        modeled_rms_pa=rms("modeled_pa"),
        molecular_rms_pa=rms("molecular_pa"),
    )
    lip = next((r for r in rows if r["y"] == 1), None)
    for name in (
        "du_dy_s",
        "dv_dx_s",
        "nu_t_m2_s",
        "nu_eff_m2_s",
        "numerical_pa",
        "molecular_pa",
        "advective_pa",
        "centered_pa",
        "computed_downward_pa",
    ):
        result["lip_" + name] = lip[name] if lip else None
    return result


def read_inputs(stack, directory):
    def read(name, header):
        stream = stack.enter_context((directory / f"{name}.csv").open(newline=""))
        return graded.table(stream, header)

    return dict(
        budgets=read("budgets", transport.BUDGET),
        transport=read("transport", transport.TRANSPORT),
        shear=read("shear", shear.SHEAR),
        growth_profiles=read("growth_profiles", graded.PROFILES),
        growth_shear=read("growth_shear", shear.SHEAR),
    )


def compare(directory, reference, window=40, *, coupled_steps=None):
    """Return (station summaries, matched samples) after validating the full run.

    Each window's first_step and last_step bound *accepted* steps. The
    clock digest covers the whole run in ordered big-endian u64, f64,
    f64 triples (step, time, dt), independent of its CSV formatting.
    For nonlinear stress pass the checked rows from graded_coupled_energy.
    """
    directory = Path(directory)
    coupled = coupled_steps is not None
    if (directory / "coupled.csv").exists() != coupled:
        raise ValueError("Coupled histories require a matching checked energy log")
    if coupled:
        coupled_steps = iter(coupled_steps)
    mesh, faces, rate = balance.configuration(directory)
    case = graded.Case(directory=directory, **mesh)
    if case.x_per_h % 2:
        raise ValueError("Growth stations require even X_PER_H")
    if type(window) is not int or window < 1 or case.samples % window:
        raise ValueError("Window must be a positive integer dividing duration")
    centres = [(a + b) / 2 for a, b in pairwise(faces)]
    amplitude = inlet_amplitude(case)
    expected_u = check_flux(case, rate, amplitude)
    if set(reference) != set(growth.STATIONS):
        raise ValueError("Incomplete or unexpected reference stations")
    measured = {x: growth.measured(reference[x]) for x in growth.STATIONS}
    for x, points in measured.items():
        if tuple(p[0] for p in points) != (growth.UPPER if x == 0 else growth.HEIGHTS):
            raise ValueError(f"Incorrect reference heights at x={x}")

    summaries, samples = [], []
    accepted = sha256()
    with ExitStack() as stack:
        inputs = read_inputs(stack, directory)
        meta = initial_state(case, inputs["transport"], expected_u)
        meta["inlet_amplitude"] = amplitude
        base = stack.enter_context(closing(graded.snapshots(case, centres)))
        previous = 0
        for step, time, legacy in base:
            n = (time - 1) % window + 1
            if n == 1:
                first = previous + 1
                interval = transport.Interval()
                mean = None
            interval.budget(inputs["budgets"], previous, step, time, case.dt_max, rate)
            previous = step
            disturbance, rms, loss = transport.transport(
                inputs["transport"], meta["mode"], step, time
            )
            if disturbance != meta["disturbance_m_s"]:
                raise ValueError(f"Changing disturbance at t={time}")
            if case.nz == 1 and rms[-1] != 0:
                raise ValueError(
                    f"Unexpected spanwise fluctuations on one plane at t={time}"
                )
            interval.wake.append(rms[-1])
            interval.losses.append(loss)
            current = snapshot(
                inputs, case, step, time, legacy, centres, faces, coupled
            )
            mean = average(mean, current, n)
            if n != window:
                continue

            # Interval.budget requires exact agreement with cumulative dt.
            elapsed = time - window
            for i, dt in enumerate(interval.durations, first):
                elapsed += dt
                if coupled:
                    row = next(coupled_steps, None)
                    if not row or (row["step"], row["time"], row["dt"]) != (
                        i,
                        elapsed,
                        dt,
                    ):
                        raise ValueError(f"Mismatched coupled clock at step {i}")
                accepted.update(struct.pack(">Qdd", i, elapsed, dt))
            common = dict(
                **meta,
                **mesh,
                rate_m3_s=rate,
                start_s=time - window,
                end_s=time,
                first_step=first,
                last_step=step,
                **interval.summary(audit=True),
            )
            for x in growth.STATIONS:
                points = list(sample(measured[x], case, x, centres, faces, mean))
                scores = summary(measured[x], points)
                summaries.append(dict(**common, x=x, **scores))
                samples.extend(dict(**common, x=x, **r) for r in points)
        for name, source in inputs.items():
            if next(source, None) is not None:
                raise ValueError(f"Extra {name}.csv records after last snapshot")
    if coupled and next(coupled_steps, None) is not None:
        raise ValueError("Extra coupled steps after last snapshot")
    graded_growth_span.enrich(directory, summaries, samples)
    digest = accepted.hexdigest()
    speed, frequency = vortex_settings(case, summaries[-1]["last_step"], digest)
    for rows in (summaries, samples):
        for row in rows:
            if not all(math.isfinite(v) for v in row.values() if isinstance(v, float)):
                raise ValueError("Nonfinite growth comparison")
            row["clock_sha256"] = digest
            row["vortex_amplitude_m_s"] = speed
            row["vortex_frequency_hz"] = frequency
    return summaries, samples


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("directory", type=Path, help="Completed --growth run")
    parser.add_argument(
        "reference", type=Path, help="Pinned Driver–Seegmiller directory"
    )
    parser.add_argument("--window", type=int, default=40, metavar="SECONDS")
    parser.add_argument(
        "--points", action="store_true", help="Write each matched profile height"
    )
    args = parser.parse_args(argv)
    try:
        summary_rows, point_rows = compare(
            args.directory, growth.load(args.reference), args.window
        )
    except (OSError, ValueError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))
    rows = point_rows if args.points else summary_rows
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
