"""Separate startup and hold loads on the uniform, open unit-cube bracket.

Each EDGE=NAME.csv is a wall-unit snapshot with matching NAME.history.csv
and NAME.budget.csv exports. Use the same target speed and end time.
Change grid, wall method or startup on matched clocks. To vary time,
halve each interval with everything else held fixed. Partial matrices are
accepted when these one-variable comparisons connect all supplied runs.
An absent integrated flag indicates the original step-start sampling.
"""

import argparse
import csv
from dataclasses import asdict, dataclass
import io
import json
import math
from pathlib import Path

from compare_bracket_walls import compare, read_history, read_snapshot_with_method


FLUID = ("transport_x_ns", "gravity_x_ns", "prescribed_change_x_ns",
         "inlet_pressure_x_ns", "outlet_pressure_x_ns", "inlet_viscosity_x_ns",
         "outlet_viscosity_x_ns", "wall_shear_x_ns")
DIAGNOSTICS = ("residual_x_ns", "pressure_discretization_x_ns", "solid_normal_x_ns",
               "transport_residual_x_ns", "pressure_residual_x_ns",
               "viscosity_residual_x_ns", "operator_residual_x_ns")
DUAL = ("dual_exterior_x_ns", "dual_blocked_x_ns", "closure_x_ns")
TRACES = ("inlet_trace_x_ns", "outlet_trace_x_ns", "constrained_shear_x_ns")
BUDGET = ("step", "time_s", "dt_s", "target_m_s", "ramp_s", "planar",
          "inlet_start_m_s", "inlet_end_m_s", "inlet_pa", "outlet_pa",
          "pressure_x_n", "viscous_x_n", "inlet_center_pa",
          "momentum_before_x_ns", "momentum_after_x_ns",
          "solid_pressure_x_ns", "solid_viscosity_x_ns", *FLUID, *DIAGNOSTICS)
AVERAGED_BUDGET = tuple("averaged" if k == "planar" else k for k in BUDGET)


def budget_method(row):
    """The averaged ledger replaces the old planar flag and only allows 1."""
    if "wall_strips" not in row:
        if "averaged" in row:
            if "planar" not in row and row["averaged"] == "1":
                return "average"
        elif row.get("planar") in ("0", "1"):
            return "planar" if row["planar"] == "1" else "full-cell"
    raise ValueError("Invalid or ambiguous wall method in momentum budget")


def same_time(a, b):
    return math.isclose(a, b, rel_tol=1e-13)


def inlet_speed(t, target, ramp):
    if t >= ramp:
        return target
    s = t / ramp
    return target * min(1., s * s * (3 - 2 * s))


def inlet_volume(t0, dt, target, ramp):
    """Exact cubic-profile integral over an accepted step on the 1 m² inlet."""
    if t0 >= ramp:
        return target * dt
    span = min(dt, ramp - t0)
    a, b = t0 / ramp, min(1., (t0 + span) / ramp)
    # Factor (F(b)-F(a))/(b-a) to avoid cancellation on very short steps.
    # F(s) = s³ - s⁴/2. The remainder of a crossing step is at target.
    squares = a*a + b*b
    mean = squares + a*b - .5*(a+b)*squares
    return target * (span * mean + (dt - span))


def check_balance(v, edge, where, *, coverage=None):
    """Check signs and units independently of the emitted residuals."""
    dt = v["dt_s"]
    # The fine part of a unit-area inlet carries half the parent mass
    # per unit area. Use the accepted footprint, including on growth.
    inlet_mass = (1. - .5 * (coverage or 0.)) / (2 * edge)
    # The projection uses the adjacent centre, not the extrapolated face.
    expected = {
        "prescribed_change_x_ns": (v["inlet_end_m_s"] - v["inlet_start_m_s"]) * inlet_mass,
        "inlet_pressure_x_ns": v["inlet_center_pa"] * dt,
        "outlet_pressure_x_ns": -v["outlet_pa"] * dt,
        "solid_pressure_x_ns": v["pressure_x_n"] * dt,
        "solid_viscosity_x_ns": v["viscous_x_n"] * dt,
    }
    for name, value in expected.items():
        if not math.isclose(v[name], value, rel_tol=1e-12):
            raise ValueError(f"Inconsistent {name} in {where}")
    # Fluid momentum change minus external inputs plus impulse on solid.
    terms = [v["momentum_after_x_ns"], -v["momentum_before_x_ns"],
             v["solid_pressure_x_ns"], v["solid_viscosity_x_ns"],
             *(-v[key] for key in FLUID)]
    stages = [v["transport_residual_x_ns"], v["viscosity_residual_x_ns"],
              v["pressure_residual_x_ns"]]
    operator = [v["residual_x_ns"], -v["pressure_discretization_x_ns"],
                v["solid_normal_x_ns"]]
    if coverage is not None:
        terms.append(-v["transfer_x_ns"])
        stages.append(v["transfer_closure_x_ns"])
        operator.extend([-v["interface_viscosity_x_ns"], -v["trace_reset_x_ns"]])
    if "constrained_shear_x_ns" in v:
        # Both strain traces are diagnostics. Only the constrained inlet
        # contributes an applied normal impulse to the fluid.
        if v["inlet_trace_x_ns"] != v["inlet_viscosity_x_ns"] or v["outlet_viscosity_x_ns"] != 0:
            raise ValueError(f"Inconsistent normal viscous impulse in {where}")
        operator.append(v["constrained_shear_x_ns"])
    # Stage residuals subtract absolute momenta. Use that scale only for the
    # first two checks, so small operator or dual errors remain detectable.
    scale = max(map(abs, terms))
    checks = [("residual_x_ns", terms, scale), ("residual_x_ns", stages, scale),
              ("operator_residual_x_ns", operator, 0.)]
    if "closure_x_ns" in v:
        dual = [v["operator_residual_x_ns"], v["transport_x_ns"],
                -v["dual_exterior_x_ns"], -v["dual_blocked_x_ns"]]
        if coverage is not None:
            dual.append(-v["interface_advection_x_ns"])
        checks.append(("closure_x_ns", dual, 0.))
    for key, parts, scale in checks:
        tolerance = 32 * math.ulp(max(scale, *map(abs, parts)))
        if abs(math.fsum(parts) - v[key]) > tolerance:
            raise ValueError(f"Inconsistent {key} in {where}")


def read_budget(path, history, method, edge, *, composite=None):
    """Check every accepted interval against the independently emitted history."""
    target = ramp = integrated = None
    previous = 0.
    momentum = None
    with path.open(encoding="utf-8", newline="") as source:
        reader = csv.DictReader(source, strict=True)
        header = reader.fieldnames or []
        columns = AVERAGED_BUDGET if "averaged" in header else BUDGET
        if len(set(header)) != len(header) or not set(columns).issubset(header):
            raise ValueError(f"{path} requires unique momentum budget columns")
        if composite is None and "parent_edge" in header:
            raise ValueError(f"{path} contains a refined run, use bracket_composite.py")
        for label, group in (("dual momentum", DUAL), ("viscous trace", TRACES)):
            if set(group).intersection(header) and not set(group).issubset(header):
                raise ValueError(f"{path} has incomplete {label} columns")
        traces = [name for name in (*DIAGNOSTICS, *DUAL, *TRACES) if name in header]
        data = {name: [] for name in ("drop", "sampling_deficit", *traces)}
        for i, row in enumerate(reader):
            where = f"{path} at step {i + 1}"
            if None in row or None in row.values():
                raise ValueError(f"Incorrect budget column count in {where}")
            if i >= len(history["dt"]) or row["step"] != str(i + 1):
                raise ValueError(f"Unexpected budget step sequence in {where}")
            if budget_method(row) != method:
                raise ValueError(f"Wall method disagrees with budget in {where}")
            flag = row.get("integrated", "0")
            if flag not in ("0", "1") or (i and integrated != (flag == "1")):
                raise ValueError(f"Invalid or changing integrated flag in {where}")
            integrated = flag == "1"
            try:
                # The interface work diagnostic is absent for one-way
                # steps and for a whole-domain child.
                values = {key: float(value) for key, value in row.items()
                          if not (composite is not None and key == "pressure_work_residual_j"
                                  and value == "")}
            except ValueError as error:
                raise ValueError(f"Invalid budget number in {where}") from error
            if not all(map(math.isfinite, values.values())):
                raise ValueError(f"Nonfinite budget value in {where}")
            t, dt = history["time"][i], history["dt"][i]
            if (values["time_s"], values["dt_s"]) != (t, dt):
                raise ValueError(f"Budget clock disagrees with history in {where}")
            if (values["pressure_x_n"], values["viscous_x_n"]) != (
                    history["pressure"][i], history["viscous"][i]):
                raise ValueError(f"Budget force disagrees with history in {where}")
            if i == 0:
                target, ramp = values["target_m_s"], values["ramp_s"]
            if (target <= 0 or ramp < 0 or
                    (target, ramp) != (values["target_m_s"], values["ramp_s"])):
                raise ValueError(f"Invalid or changing inlet configuration in {where}")
            if integrated and ramp == 0:
                raise ValueError(f"Integrated transport requires a positive ramp in {where}")
            start = inlet_speed(previous, target, ramp)
            end = inlet_speed(t, target, ramp)
            if (not math.isclose(values["inlet_start_m_s"], start, rel_tol=1e-12)
                    or not math.isclose(values["inlet_end_m_s"], end, rel_tol=1e-12)):
                raise ValueError(f"Prescribed inlet profile mismatch in {where}")
            prescribed = inlet_volume(previous, dt, target, ramp)
            expected = prescribed if integrated else start * dt
            # Allow for roundoff in the sum over up to 256² open faces.
            if not math.isclose(history["transport"]["inlet"][i], expected, rel_tol=1e-10):
                raise ValueError(f"Transported inlet volume mismatch in {where}")
            data["sampling_deficit"].append(prescribed - expected)
            if momentum is not None and momentum != values["momentum_before_x_ns"]:
                raise ValueError(f"Discontinuous momentum in {where}")
            coverage = composite(i, values, where) if composite is not None else None
            check_balance(values, edge, where, coverage=coverage)
            momentum = values["momentum_after_x_ns"]
            data["drop"].append(values["inlet_pa"] - values["outlet_pa"])
            for name in traces:
                data[name].append(values[name])
            previous = t
    if len(data["drop"]) != len(history["dt"]):
        raise ValueError(f"{path} does not cover the accepted history")
    return target, ramp, integrated, data


def window(history, budget, first, last, target, ramp):
    """Integrate signed quantities without cancellation between windows."""
    steps = range(first, last)
    dt = history["dt"]
    duration = math.fsum(dt[i] for i in steps)

    def integral(series):
        return math.fsum(dt[i] * series[i] for i in steps)

    def total(series):
        return math.fsum(series[i] for i in steps)

    pressure, viscous = history["pressure"], history["viscous"]
    impulse = math.fsum(dt[i] * force[i] for i in steps for force in (pressure, viscous))
    volumes = history["transport"]
    # The split includes the entire ramp. Its integral on the unit
    # inlet equals half the target rate times the ramp duration, even
    # when a variable step straddles the instant it reaches the target.
    prescribed = target * (duration - (ramp / 2 if first == 0 else 0.))
    inlet = total(volumes["inlet"])
    samples = dict(
        start_s=history["time"][first - 1] if first else 0.,
        end_s=history["time"][last - 1],
        steps=len(steps),
        max_dt_s=max(dt[i] for i in steps),
        pressure_impulse_x_ns=integral(pressure),
        viscous_impulse_x_ns=integral(viscous),
        impulse_x_ns=impulse,
        mean_force_x_n=impulse / duration,
        peak_abs_force_x_n=max(abs(pressure[i] + viscous[i]) for i in steps),
        mean_pressure_drop_pa=integral(budget["drop"]) / duration,
        inlet_m3=inlet,
        prescribed_inlet_m3=prescribed,
        inlet_deficit_m3=prescribed - inlet,
        sampling_deficit_m3=total(budget["sampling_deficit"]),
        outlet_net_m3=total(volumes["outlet"]),
        volume_error_m3=total(volumes["balance"]),
        max_step_volume_error_m3=max(abs(volumes["balance"][i]) for i in steps),
        max_step_residual_x_ns=max(abs(budget["residual_x_ns"][i]) for i in steps),
        **{name: total(budget[name]) for name in DIAGNOSTICS},
    )
    if not all(map(math.isfinite, samples.values())):
        raise ValueError("Window total is outside the representable range")
    # Older budgets omit dual fluxes and traces. Never imply perfect closure.
    for name in (*DUAL, *TRACES):
        samples[name] = total(budget[name]) if name in budget else None
    return samples


@dataclass
class Run:
    edge: int
    method: str
    target: float
    ramp: float
    integrated: bool
    times: list
    startup: dict
    hold: dict
    inner_shear_pa: float
    inner_distance_m: float
    inner_y_plus: float
    pressure: list
    viscous: list
    drop: list
    inlet: list
    sampling_deficit: list

    def key(self):
        # Startup is one factor with three possible treatments.
        return self.edge, self.method, (self.ramp, self.integrated), len(self.times)


def load_run(spec, split):
    edge, filename = spec.split("=", 1)
    n, path = int(edge), Path(filename)
    if not 8 <= n <= 256:
        raise ValueError("Use edge counts from 8 to 256")
    data, method = read_snapshot_with_method(path, n, uniform=True)
    end, patches, units, spacing = data
    if units is None or spacing is None:
        raise ValueError(f"{path} needs complete wall units")
    history = read_history(path, end)
    if "transport" not in history or any(history["expanded"]):
        raise ValueError(f"{path} requires an open uniform run without growth")
    times = history["time"]
    matches = [i + 1 for i, t in enumerate(times) if same_time(t, split)]
    if len(matches) != 1 or matches[0] == len(times):
        raise ValueError(f"{path} needs one accepted interior sample at the split time")
    mid = matches[0]
    target, ramp, integrated, budget = read_budget(path.with_suffix(".budget.csv"), history, method, n)
    if ramp > split and not same_time(ramp, split):
        raise ValueError(f"{path} has a ramp extending into the hold window")
    # Verify the actual clipped patch area in every cell on the inner wall.
    wall = compare(patches, patches, n, units)
    if not all(map(math.isfinite, (wall["mean"], wall["innerYMean"], spacing))):
        raise ValueError(f"{path} has a nonfinite inner wall mean")
    return Run(n, method, target, ramp, integrated, times,
               window(history, budget, 0, mid, target, ramp),
               window(history, budget, mid, len(times), target, ramp),
               wall["mean"] / 1000, spacing, wall["innerYMean"],
               history["pressure"], history["viscous"], budget["drop"],
               history["transport"]["inlet"], budget["sampling_deficit"])


def check_runs(runs):
    if len(runs) < 2:
        raise ValueError("Supply at least two runs")
    if any(run.target != runs[0].target for run in runs):
        raise ValueError("Use the same target inlet speed")
    if len({run.ramp for run in runs if run.ramp}) > 1:
        raise ValueError("Use one positive ramp duration across all ramped cases")
    clocks = {}
    for run in runs:
        schedule = clocks.setdefault(len(run.times), run.times)
        if any(not same_time(a, b) for a, b in zip(schedule, run.times)):
            raise ValueError("Equal step counts require matching accepted clocks")
    counts = sorted(clocks)
    for n, m in zip(counts, counts[1:]):
        coarse, fine = clocks[n], clocks[m]
        if m != 2 * n or any(
                not same_time(fine[2 * i + 1], t)
                or not same_time(fine[2 * i], (t + (coarse[i - 1] if i else 0.)) / 2)
                for i, t in enumerate(coarse)):
            raise ValueError("Time refinement must halve each accepted interval")

    # A partial matrix can distinguish one effect at a time only when
    # each case is linked to the others by single-variable comparisons.
    pending = {run.key() for run in runs}
    if len(pending) != len(runs):
        raise ValueError("Duplicate grid, method, startup and schedule")
    queue = [pending.pop()]
    while queue:
        case = queue.pop()
        neighbours = {other for other in pending
                      if sum(a != b for a, b in zip(case, other)) == 1
                      and max(case[-1], other[-1]) <= 2 * min(case[-1], other[-1])}
        queue.extend(neighbours)
        pending.difference_update(neighbours)
    if pending:
        raise ValueError("Supply matching controls to vary one factor at a time")


def rows(runs):
    for run in runs:
        for label, values in (("startup", run.startup), ("hold", run.hold)):
            yield dict(edge=run.edge, wall=run.method, target_m_s=run.target,
                       ramp_s=run.ramp, run_steps=len(run.times), window=label, **values,
                       endpoint_inner_shear_pa=run.inner_shear_pa if label == "hold" else None,
                       endpoint_inner_distance_m=run.inner_distance_m if label == "hold" else None,
                       endpoint_inner_y_plus=run.inner_y_plus if label == "hold" else None,
                       integrated=int(run.integrated))


def study(specs, split, as_csv=False, html=None):
    if not math.isfinite(split) or split <= 0:
        raise ValueError("Supply a finite positive split time in seconds")
    runs = [load_run(spec, split) for spec in specs]
    check_runs(runs)
    if html is not None:
        if as_csv:
            raise ValueError("Select only one report format")
        text = Path(__file__).with_name("bracket_startup.html").read_text(encoding="utf-8")
        encoded = json.dumps([asdict(run) for run in runs], allow_nan=False, separators=(",", ":"))
        with Path(html).open("x", encoding="utf-8") as report:
            report.write(text.replace("/*STUDY*/", encoded.replace("<", "\\u003c")))
        return f"Wrote {len(runs)} runs to {html}"
    records = list(rows(runs))
    if as_csv:
        output = io.StringIO()
        writer = csv.DictWriter(output, fieldnames=list(records[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(records)
        return output.getvalue().rstrip("\n")
    lines = [
        f"Open bracket at {runs[0].target:g} m/s. Split at {split * 1000:g} ms, "
        f"end at {runs[0].times[-1] * 1000:g} ms.",
        "Zero ramp starts with the inlet at target speed. The initial velocity projection "
        "is outside the recorded intervals. Positive ramps start from rest.",
        "Sampling deficit is the prescribed inlet integral minus the amount implied "
        "by the transport rule. Positive values indicate undersampling.",
        "Δp is the mean inlet minus outlet pressure and includes acceleration.",
        "Impulses and drag cover the whole solid along X. Inner shear is the final "
        "area mean magnitude.",
        "ΔV is inflow minus net outflow. The residual is the fluid momentum change "
        "minus net impulse using the reported surface loads. Both are signed window totals.",
        "",
        "| Grid | Wall | Ramp (ms) | Run steps | Startup | Window | Δp (Pa) | Pressure (mN·s) "
        "| Viscous (mN·s) | Net (mN·s) | Mean (mN) | Peak abs (mN) | Shear (mPa) "
        "| Sampling deficit (mL) | ΔV (m³) | Residual (N·s) |",
        "|---|---|---:|---:|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
    ]
    for r in records:
        shear = r["endpoint_inner_shear_pa"]
        display = "—" if shear is None else f"{1000 * shear:.6g}"
        startup = "projected" if not r["ramp_s"] else (
            "interval mean" if r["integrated"] else "step start")
        lines.append(
            f"| {r['edge']}³ | {r['wall']} | {1000 * r['ramp_s']:.6g} | {r['run_steps']} "
            f"| {startup} | {r['window']} | {r['mean_pressure_drop_pa']:.6g} "
            f"| {1000 * r['pressure_impulse_x_ns']:.6g} | {1000 * r['viscous_impulse_x_ns']:.6g} "
            f"| {1000 * r['impulse_x_ns']:.6g} "
            f"| {1000 * r['mean_force_x_n']:.6g} | {1000 * r['peak_abs_force_x_n']:.6g} "
            f"| {display} | {1e6 * r['sampling_deficit_m3']:.6g} "
            f"| {r['volume_error_m3']:.3e} | {r['residual_x_ns']:.3e} |")
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--split-s", type=float, required=True,
                        help="accepted time separating startup and hold, in seconds")
    output = parser.add_mutually_exclusive_group()
    output.add_argument("--csv", action="store_true", help="emit per-window data in SI units")
    output.add_argument("--html", type=Path, metavar="PATH", help="create a new offline report")
    parser.add_argument("runs", nargs="+", metavar="EDGE=NAME.csv")
    args = parser.parse_args()
    try:
        print(study(args.runs, args.split_s, args.csv, args.html))
    except (OSError, KeyError, TypeError, ValueError, csv.Error, OverflowError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
