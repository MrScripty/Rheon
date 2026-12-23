"""Audit the three wet parent velocities of the layer_sweep plate test.

Use --trace for signed SI values by interval. Default output reports RMS
errors over the cycle and signed impulse differences for the two windows.
Internal stresses inferred from a layer budget include any lateral flux.
"""

import argparse
import csv
from dataclasses import asdict, dataclass
import math
from pathlib import Path
import sys

from bracket_layer import Column, schedule
from plate_layer_reference import cumulative_impulse_pa_s, shear_pa
from plate_transition_reference import RAMP_S, RHO_KG_M3, cell_average_m_s

DIRECT = {"ordinary": "full-cell", "planar": "planar", "average": "average"}
STRIPS = ("short", "taper", "strips", "long-taper")
METHODS = (*DIRECT, *STRIPS)
BUDGET = (
    "peak_stability",
    "momentum_error_ns",
    "energy_error_j",
    "loss_j",
    "damping_j",
    "correction_j",
    "source_work_j",
    "reset_work_j",
    "kick_work_j",
    "profile_scalars",
)


@dataclass(frozen=True, order=True)
class Case:
    n: int
    lateral: int
    wet: float
    steps: int
    method: str

    @property
    def edges(self):
        return 0.0, self.wet / self.n, (self.wet + 1) / self.n, (self.wet + 2) / self.n


@dataclass(frozen=True)
class Sample:
    applied: float
    endpoint: float
    u: tuple
    transverse: float
    stability: float


def parse(lines):
    """Consume one or more completed sweeps, ignoring unrelated test output."""
    current = None
    samples = []
    for line in lines:
        if "test result: FAILED" in line or "panicked at" in line:
            raise ValueError("Failed Rust plate run")
        tag, _, tail = line.rpartition(" ... ")[2].strip().partition(" ")
        if tag not in ("LAYER", "LAYER_SUM", "LAYER_LIMIT"):
            continue
        n, lateral, wet, steps, method, *raw = tail.split(",")
        c = Case(int(n), int(lateral), float(wet), int(steps), method)
        if (
            c.n not in (64, 128)
            or c.lateral != 32
            or c.steps not in (24, 48)
            or c.wet not in (0.16, 0.5, 0.88, 1.0)
            or c.method not in METHODS
        ):
            raise ValueError(f"Unsupported layer experiment {c}")
        if current and c != current:
            raise ValueError(f"Interrupted history {current}")
        if tag == "LAYER_LIMIT":
            raise ValueError(f"Rejected viscous step for {c}, stability {raw}")
        values = list(map(float, raw))
        if not all(map(math.isfinite, values)):
            raise ValueError(f"Nonfinite measurement {c}")
        if tag == "LAYER":
            step, applied, endpoint, u, v, w, peak, stability = values
            if step != len(samples) + 1 or peak < 0.0 or not 0 < stability <= 1.0:
                raise ValueError(f"Invalid step, transverse peak or stability {c}")
            samples.append(Sample(applied, endpoint, (u, v, w), peak, stability))
            current = c
        else:
            budget = dict(zip(BUDGET, values, strict=True))
            if len(samples) != c.steps or budget["peak_stability"] != max(
                r.stability for r in samples
            ):
                raise ValueError(f"Missing intervals or wrong stability bound {c}")
            if (
                min(values[1:6]) < 0
                or max(values[1:3]) >= 1e-12
                or not values[-1].is_integer()
                or values[-1] < 0
                or (values[-1] > 0) != (method in STRIPS)
                or (method in DIRECT and any(values[i] for i in (4, 6, 7)))
            ):
                raise ValueError(f"Invalid profile count or balance {c}")
            budget["profile_scalars"] = int(values[-1])
            yield c, samples, budget
            current, samples = None, []
    if current:
        raise ValueError(f"Incomplete history {current}")


def close(left, right, name):
    if not math.isclose(left, right, abs_tol=5e-13, rel_tol=1e-10):
        raise ValueError(f"Inconsistent {name} ({left} vs {right})")


def direct_flux(column, velocity):
    """Resolve wall reactions on the first three layers and the first two bulk links.

    The effective stress past a cut is the bulk traction plus the part
    of the wall load distributed to fluid farther from the wall.
    """
    drag = [0.0] * 3
    for k, i, j, a, b in column.wall:
        force = k * (a * velocity[i] + b * velocity[j])
        drag[i] += a * force
        drag[j] += b * force
    bulk = [k * (velocity[j] - velocity[i]) for k, i, j, _, _ in column.bulk[:2]]
    return [math.fsum(drag), bulk[0] + drag[1] + drag[2], bulk[1] + drag[2]], bulk


def reference_means(c, t):
    return tuple(cell_average_m_s(t, a, b) for a, b in zip(c.edges, c.edges[1:]))


def trace(c, samples):
    edges = c.edges
    mass = [RHO_KG_M3 * (b - a) for a, b in zip(edges, edges[1:])]
    explicit = Column(c.n, c.wet, DIRECT[c.method]) if c.method in DIRECT else None
    old = exact_old = (0.0,) * 3
    cumulative = [0.0] * 4
    for step, (r, (dt, mean, change)) in enumerate(
        zip(samples, schedule(c.steps), strict=True), 1
    ):
        start, t = (step - 1) * dt, step * dt
        exact = reference_means(c, t)
        out = dict(
            **asdict(c),
            step=step,
            time_s=t,
            drive_m_s=change,
            mean_kick_m_s=mean,
            transverse_m_s=r.transverse,
            stability=r.stability,
            endpoint_pa=r.endpoint,
            exact_endpoint_pa=shear_pa(t, 0.0),
        )
        # The accelerating frame contributes rho*width*dU per unit area.
        # Positive flux at the lower boundary removes X momentum.
        impulse = [r.applied * dt]
        for i in range(3):
            impulse.append(impulse[-1] + mass[i] * (r.u[i] - old[i] - change))
        for i, y in enumerate(edges):
            goal = cumulative_impulse_pa_s(t, y)
            before = cumulative_impulse_pa_s(start, y)
            cumulative[i] += impulse[i]
            out[f"flux{i}_pa"] = impulse[i] / dt
            out[f"target{i}_pa"] = (goal - before) / dt
            out[f"defect{i}_pa_s"] = cumulative[i] - goal
        for i, m in enumerate(mass):
            lo, hi = out[f"defect{i}_pa_s"], out[f"defect{i + 1}_pa_s"]
            out[f"u{i}_m_s"] = r.u[i]
            out[f"exact{i}_m_s"] = exact[i]
            out[f"lower{i}_m_s"] = -lo / m
            out[f"upper{i}_m_s"] = hi / m
            close((hi - lo) / m, r.u[i] - exact[i], f"layer {i} momentum")
        if explicit:
            measured, bulk = direct_flux(explicit, [v + mean for v in old])
            prescribed, _ = direct_flux(explicit, exact_old)
            kicked, _ = direct_flux(explicit, [v + mean for v in exact_old])
            close(measured[0], r.applied, "applied wall stress")
            close(direct_flux(explicit, r.u)[0][0], r.endpoint, "endpoint wall stress")
            for i in range(3):
                # Split error at this interface between the spatial rule
                # at the exact start, temporal sampling of the drive, and
                # using the actual starting velocities. A finite 3D patch
                # also has side fluxes and transverse strain.
                first = shear_pa(start, edges[i])
                formula = prescribed[i] - first
                timing = kicked[i] - prescribed[i] - (out[f"target{i}_pa"] - first)
                velocity = measured[i] - kicked[i]
                residual = out[f"flux{i}_pa"] - measured[i]
                out[f"formula{i}_pa"] = formula
                out[f"timing{i}_pa"] = timing
                out[f"input{i}_pa"] = velocity
                out[f"remainder{i}_pa"] = residual
                if i:
                    out[f"bulk{i}_pa"] = bulk[i - 1]
                    out[f"scatter{i}_pa"] = measured[i] - bulk[i - 1]
        yield out
        old, exact_old = r.u, exact


def rms(values):
    seq = list(values)
    return math.hypot(*seq) / math.sqrt(len(seq))


def summarize(c, rows, budget):
    def error(a, b):
        return rms(r[a] - r[b] for r in rows)

    def relative(a, b):
        return 100 * error(a, b) / rms(r[b] for r in rows)

    row = dict(
        **asdict(c),
        **budget,
        peak_transverse_m_s=max(r["transverse_m_s"] for r in rows),
        applied_pct=relative("flux0_pa", "target0_pa"),
        endpoint_pct=relative("endpoint_pa", "exact_endpoint_pa"),
    )
    for j, name in enumerate(("ramp", "hold")):
        ref = cumulative_impulse_pa_s((j + 1) * RAMP_S, 0.0) - cumulative_impulse_pa_s(
            j * RAMP_S, 0.0
        )
        chunk = rows[j * c.steps // 2 : (j + 1) * c.steps // 2]
        row[f"{name}_pct"] = 100 * (
            math.fsum(r["flux0_pa"] for r in chunk) * 2 * RAMP_S / c.steps / ref - 1
        )
    for i in range(4):
        row[f"flux{i}_rms_pa"] = error(f"flux{i}_pa", f"target{i}_pa")
    for i in range(3):
        row[f"u{i}_rms_m_s"] = error(f"u{i}_m_s", f"exact{i}_m_s")
        row[f"u{i}_pct"] = relative(f"u{i}_m_s", f"exact{i}_m_s")
        for side in ("lower", "upper"):
            row[f"{side}{i}_rms_m_s"] = rms(r[f"{side}{i}_m_s"] for r in rows)
        if c.method in DIRECT:
            for term in ("formula", "timing", "input", "remainder"):
                row[f"{term}{i}_rms_pa"] = rms(r[f"{term}{i}_pa"] for r in rows)
    return row


def analyse(paths, *, detailed=False):
    found = set()
    result = []
    for path in paths:
        with path.open() as stream:
            cases = list(parse(stream))
        if not cases:
            raise ValueError(f"No measurements found in {path}")
        for c, samples, budget in cases:
            if c in found:
                raise ValueError(f"Duplicate measurement {c}")
            found.add(c)
            rows = list(trace(c, samples))
            if detailed:
                result.extend(rows)
            else:
                result.append(summarize(c, rows, budget))
    if not found:
        raise ValueError("Missing plate measurements")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", nargs="+", type=Path)
    parser.add_argument("--trace", action="store_true")
    args = parser.parse_args()
    try:
        rows = analyse(args.logs, detailed=args.trace)
    except (ValueError, OSError, ArithmeticError) as e:
        parser.error(str(e))
    fields = dict.fromkeys(key for row in rows for key in row)
    writer = csv.DictWriter(sys.stdout, fields, lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
