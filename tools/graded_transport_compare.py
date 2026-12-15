"""Compare donor and limited graded 2DBFS cases in consecutive ten-second windows.

Supply REF_DIR DONOR_ROOT LIMITED_ROOT [CASE_NAME ...]. By default, pair every
case directory in LIMITED_ROOT. Identical metadata, numerical inlet tables and
initial disturbance are required. The scalar methods must also match within
each pair. Missing scalar_transport.csv means donor on all axes. The scalar_x
column records the streamwise method. Only a donor may lack transport.csv, in which
case it is treated as an unseeded legacy run with blank wake and energy entries.

Scores use mean fields at the 10 integer-second endpoints. Pooled U and V RMS
give one vote per covered measured point. Reattachment shift is signed from
the preceding window. Wake RMS combines the 10 spanwise fluctuation norms.
Positive advection loss denotes energy removed internally, excluding boundary
transport and divergence work. Step counts and energy cover the full interval
since the previous window. First/last steps refer to saved snapshots.

dt_history is matched only while all accepted intervals since startup agree
exactly. Adaptive comparisons still use identical physical sample times.
window_dt_match checks just the current interval.
"""

import argparse
from contextlib import ExitStack, closing
import csv
from dataclasses import dataclass, field, replace
import math
from pathlib import Path
import sys

import backstep_reference
import graded_backstep_compare as graded

WINDOW = 10
BUDGET = (
    "step,time,dt,attempts,div_max,momentum_cfl,scalar_cfl,inlet,outlet,"
    "net_rate,k_defect,omega_defect,work_residual"
)
TRANSPORT = (
    "step,time,mode,disturbance_m_s,impulse_x_ns,impulse_y_ns,impulse_z_ns,"
    "kinetic_transport_j,divergence_work_j,donor_dissipation_j,explicit_increment_j,"
    "reconstruction_work_j,rk_mixing_loss_j,u_rms_m_s,v_rms_m_s,w_rms_m_s,wake_rms_m_s"
)


def scalar_method(directory):
    """Return the streamwise scalar method. Both transverse axes use donor."""
    path = directory / "scalar_transport.csv"
    try:
        with path.open(newline="") as stream:
            rows = graded.table(stream, "x,y,z")
            row = next(rows, None)
            if (
                row not in (["donor", "donor", "donor"], ["limited", "donor", "donor"])
                or next(rows, None) is not None
            ):
                raise ValueError(
                    f"Expected one supported scalar transport row in {path}"
                )
            return row[0]
    except FileNotFoundError:
        return "donor"


def inlet(case):
    # centres checks the complete mesh and physical traces. Compare all
    # numerical values as well, including the unexposed initialization rows.
    y = graded.centres(case)
    with (case.directory / "inlet.csv").open(newline="") as stream:
        rows = graded.table(stream, graded.INLET)
        layers = [graded.numbers(row) for row in rows]
    return y, layers


def transport(rows, mode, step, time):
    row = graded.record(rows, TRANSPORT)
    if (int(row[0]), float(row[1]), row[2]) != (step, time, mode):
        raise ValueError(f"Invalid transport mode or clock at t={time}")
    amplitude, *totals, u, v, w, wake = graded.numbers(row[3:])
    dissipation, increment, work, mixing = totals[-4:]
    if (
        (amplitude != 0 and amplitude < sys.float_info.min)
        or min(dissipation, increment, mixing, u, v, w, wake) < 0
        or not math.isclose(math.hypot(u, v, w), wake, rel_tol=1e-10)
        or (mode == "donor" and (work != 0 or mixing != 0))
        or (time == 0 and any(totals))
        or (time == 0 and amplitude == 0 and wake > 1e-12)
    ):
        raise ValueError(f"Invalid transport totals or wake at t={time}")
    loss = math.fsum((dissipation, mixing, -increment, -work))
    return amplitude, (u, v, w, wake), loss


@dataclass
class Interval:
    durations: list = field(default_factory=list)
    retries: int = 0
    div: float = 0.0
    work: float = 0.0
    inlet_error: float = 0.0
    net_rate: float = 0.0
    momentum_cfl: float = 0.0
    scalar_cfl: float = 0.0
    k_defect: float = 0.0
    omega_defect: float = 0.0
    wake: list = field(default_factory=list)
    losses: list = field(default_factory=list)

    def budget(self, rows, start, step, time, dt_max, rate):
        previous = time - 1
        for expected in range(start + 1, step + 1):
            row = graded.record(rows, BUDGET)
            t, dt = graded.numbers(row[1:3])
            attempts = int(row[3])
            div, momentum, scalar, incoming, outgoing, net, k, omega, work = (
                graded.numbers(row[4:])
            )
            if (
                int(row[0]) != expected
                or not 1 <= attempts < 2**32
                or not sys.float_info.min <= dt <= dt_max
                or previous + dt != t
                or not previous < t <= time
                or (t == time) != (expected == step)
            ):
                raise ValueError(
                    f"Invalid accepted step or budget clock at step {expected}"
                )
            if (
                not 0 <= div <= 1e-7
                or not 0 <= momentum <= 1
                or not 0 <= scalar <= 1
                or min(k, omega) < 0
                or abs(incoming - rate) > 1e-10 * (1 + abs(rate))
                or abs(outgoing - incoming) > 1e-10 * (1 + abs(incoming))
                or net != outgoing - incoming
            ):
                raise ValueError(
                    f"Invalid budget or section balance at step {expected}"
                )
            self.durations.append(dt)
            self.retries += attempts - 1
            self.div = max(self.div, div)
            self.work = max(self.work, abs(work))
            self.inlet_error = max(self.inlet_error, abs(incoming - rate))
            self.net_rate = max(self.net_rate, abs(net))
            self.momentum_cfl = max(self.momentum_cfl, momentum)
            self.scalar_cfl = max(self.scalar_cfl, scalar)
            self.k_defect = max(self.k_defect, k)
            self.omega_defect = max(self.omega_defect, omega)
            previous = t

    def summary(self, audit=False):
        result = dict(
            steps=len(self.durations),
            retries=self.retries,
            div_max=self.div,
            work_residual_max=self.work,
            wake_rms_m_s=math.hypot(*self.wake) / math.sqrt(len(self.wake))
            if self.wake
            else None,
            advection_loss_j=math.fsum(self.losses) if self.losses else None,
        )
        if audit:
            result.update(
                dt_min=min(self.durations),
                dt_peak=max(self.durations),
                inlet_error_max_m3_s=self.inlet_error,
                net_rate_max_m3_s=self.net_rate,
                momentum_cfl_max=self.momentum_cfl,
                scalar_cfl_max=self.scalar_cfl,
                k_defect_max=self.k_defect,
                omega_defect_max=self.omega_defect,
            )
        return result


def pooled(scores, component):
    weights = [scores[f"profile_count_{x}"] for x in graded.STATIONS]
    terms = [
        math.sqrt(n) * scores[f"{component}_rms_{x}"]
        for n, x in zip(weights, graded.STATIONS, strict=True)
        if n
    ]
    return math.hypot(*terms) / math.sqrt(sum(weights)) if terms else None


def windows(ref, case, y, rate, mode, *, window=WINDOW, audit=False):
    if type(window) is not int or window < 1:
        raise ValueError("Expected a positive integer window in seconds")
    if case.samples % window:
        raise ValueError("Expected a whole number of windows")
    with ExitStack() as stack:

        def read(name, header):
            stream = stack.enter_context((case.directory / name).open(newline=""))
            return graded.table(stream, header)

        budgets = read("budgets.csv", BUDGET)
        transport_rows = None
        if audit or mode == "limited" or (case.directory / "transport.csv").exists():
            transport_rows = read("transport.csv", TRANSPORT)
            amplitude, seed, _ = transport(transport_rows, mode, 0, 0)
        else:
            amplitude, seed = 0.0, (0.0,) * 4
        previous_step = 0
        previous_x = None
        snapshots = stack.enter_context(closing(graded.snapshots(case, y)))
        for step, time, fields in snapshots:
            n = (time - 1) % window + 1
            if n == 1:
                interval = Interval()
                first_step = step
                mean = fields
            else:
                for key, values in fields.items():
                    trace = mean[key]
                    for i, value in enumerate(values):
                        trace[i] += (value - trace[i]) / n
            interval.budget(budgets, previous_step, step, time, case.dt_max, rate)
            previous_step = step
            if transport_rows is not None:
                current, rms, loss = transport(transport_rows, mode, step, time)
                if current != amplitude:
                    raise ValueError(f"Changing disturbance at t={time}")
                interval.wake.append(rms[-1])
                interval.losses.append(loss)
            if n != window:
                continue
            scores = graded.scores(ref, case, y, mean)
            x = scores["reattachment"]
            scores.update(
                u_rms=pooled(scores, "u"),
                v_rms=pooled(scores, "v"),
                reattachment_shift=x - previous_x
                if None not in (x, previous_x)
                else None,
                first_step=first_step,
                last_step=step,
                **interval.summary(audit),
            )
            previous_x = x
            yield amplitude, seed, interval.durations, scores
        if next(budgets, None) is not None or (
            transport_rows is not None and next(transport_rows, None) is not None
        ):
            raise ValueError("Extra budget or transport records")


def paired_windows(ref, donor, limited, *, window=WINDOW, audit=False):
    """Yield common controls, imposed volume rate and two sets of field scores.

    An audit requires both transport logs and includes per-step budget extrema.
    """
    a, b = map(graded.metadata, (donor, limited))
    if replace(a, directory=limited) != b:
        raise ValueError("Mismatched case metadata or sample duration")
    scalar_x = scalar_method(donor)
    if scalar_x != scalar_method(limited):
        raise ValueError("Mismatched scalar transport methods")
    y, layers = inlet(a)
    if (y, layers) != inlet(b):
        raise ValueError("Mismatched inlet geometry or profile")
    rate = math.fsum(
        (high - low) * speed * a.span_h for _, low, high, speed, *_ in layers
    )
    if not 0 < rate < math.inf:
        raise ValueError("Invalid imposed flow")
    mesh = {name: getattr(a, name) for name in graded.META.split(",")}
    matched = True
    with (
        closing(windows(ref, a, y, rate, "donor", window=window, audit=audit)) as left,
        closing(
            windows(ref, b, y, rate, "limited", window=window, audit=audit)
        ) as right,
    ):
        for index, (base, trial) in enumerate(zip(left, right, strict=True)):
            amplitude, seed, dt, donor_scores = base
            other, initial, times, limited_scores = trial
            if amplitude != other or not all(
                math.isclose(x, y, rel_tol=1e-12, abs_tol=1e-12)
                for x, y in zip(seed, initial, strict=True)
            ):
                raise ValueError("Mismatched disturbance or initial wake")
            equal = dt == times
            matched &= equal
            row = dict(
                case=donor.name,
                **mesh,
                disturbance_m_s=amplitude,
                first_time=index * window + 1,
                last_time=(index + 1) * window,
                sample_count=window,
                dt_history="matched" if matched else "adaptive",
                window_dt_match=int(equal),
                scalar_x=scalar_x,
            )
            for scores in (donor_scores, limited_scores):
                if not all(math.isfinite(x) for x in scores.values() if x is not None):
                    raise ValueError("Nonfinite window diagnostic")
            yield row, rate, donor_scores, limited_scores


def pair(ref, donor, limited):
    for row, _, base, trial in paired_windows(ref, donor, limited):
        for mode, scores in (("donor", base), ("limited", trial)):
            row.update({f"{mode}_{key}": value for key, value in scores.items()})
        yield row


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("ref_dir", type=Path)
    parser.add_argument("donor_root", type=Path)
    parser.add_argument("limited_root", type=Path)
    parser.add_argument("case_name", nargs="*")
    args = parser.parse_args(argv)
    context = ""
    try:
        ref = backstep_reference.load(args.ref_dir)
        names = args.case_name or sorted(
            p.name for p in args.limited_root.iterdir() if p.is_dir()
        )
        if (
            not names
            or len(set(names)) != len(names)
            or any(
                not name or name == ".." or Path(name).name != name for name in names
            )
        ):
            raise ValueError("Expected distinct case directory names")
        rows = []
        for name in names:
            context = f"{name}: "
            rows.extend(pair(ref, args.donor_root / name, args.limited_root / name))
    except (OSError, ValueError, ArithmeticError, csv.Error) as exc:
        parser.error(context + str(exc))
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
