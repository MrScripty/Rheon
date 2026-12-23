"""Check and summarize the transient strip transition_sweep test logs.

One output row per complete case. Width is in thirty-seconds of a metre.
The first coordinate is normal density. The axis is the direction in
which resolution changes, X (0) or Z (2). Supply --profiles for one row
per spatial bin instead. Errors are signed fractional differences unless
named RMS, peak or absolute. Velocity and shear use SI units.
"""

import argparse
import csv
from dataclasses import dataclass
from functools import lru_cache
import math
from pathlib import Path
import sys

from plate_transition_reference import cell_average_m_s, cumulative_impulse_pa_s, shear_pa


END = .012
RAMP = .006
AREA = .25**2
TOTAL = cumulative_impulse_pa_s(END)
RISING = cumulative_impulse_pa_s(RAMP)
HOLD = TOTAL - RISING
GROUPS = ((64, 32, 24), (128, 32, 24), (64, 64, 24), (128, 32, 48))
WET = (1., .5, .16, .88)
BUDGET = ("columns", "omitted", "reduced_columns", "profile_scalars", "mean_impulse_pa_s",
          "momentum_error_ns", "energy_error_j", "loss_j", "damping_j", "correction_j",
          "source_work_j", "reset_work_j")


@dataclass(frozen=True, order=True)
class Case:
    normal: int
    lateral: int
    wet: float
    steps: int
    axis: int
    width: int
    reduced: int

    @property
    def bins(self):
        return self.lateral//4

    @property
    def group(self):
        return self.normal, self.lateral, self.steps

    def changed(self, i):
        # Two X half footprints per wall cell. A Z boundary never
        # cuts a pair. X samples sit at the edges of the wall cell.
        x = i - self.bins//2
        center = (x+.5)*32/self.lateral
        shift = 16/self.lateral if self.axis == 0 else 0.
        half = self.width/2
        return sum(-half <= center+d < half for d in (-shift, shift))/2

    def band_columns(self):
        # A top plane has L active X cells and L-1 interior X links.
        # The Z extent has L rows. The widest control covers the plane.
        length = self.lateral//2
        width = self.width*self.lateral//32
        if self.axis == 0:
            return length*min(width, length-1)
        return (length-1)*min(width, length)

    def variants(self):
        modes = [(0, 0), (32, 0), (2, 0), (4, 0), (4, 4), (4, 8)]
        if self.lateral == 32 and self.steps == 24:
            modes.extend([(2, 8), (4, 2), (32, 8)])
        return modes


@dataclass(frozen=True)
class Sample:
    area: float
    refined: float
    applied: float
    endpoint: float
    speed: float
    normal: float
    spanwise: float
    x_gradient: float
    z_gradient: float


def close(value, reference, label):
    if not math.isclose(value, reference, rel_tol=1e-11, abs_tol=2e-14):
        raise ValueError(f"Inconsistent {label}, got {value}, expected {reference}")


def validate(c, summary, data):
    if len(data) != c.bins*c.steps:
        raise ValueError(f"Truncated plate history {c}")
    if any(not summary[k].is_integer() or summary[k] < 0 for k in BUDGET[:4]):
        raise ValueError("Invalid column or profile count")
    if summary["columns"] <= 0 or summary["profile_scalars"] < 3*summary["columns"]:
        raise ValueError("Missing wall profiles")
    if (any(summary[k] < 0 for k in BUDGET[5:10])
            or max(summary["momentum_error_ns"], summary["energy_error_j"]) >= 1e-12):
        raise ValueError("Failed momentum or energy audit")
    if c.reduced and summary["omitted"] or not c.reduced and summary["reduced_columns"]:
        raise ValueError("Unexpected column treatment")
    if c.band_columns() != summary["omitted"] + summary["reduced_columns"]:
        raise ValueError("Band column count disagrees with the upper plate")
    for j, r in enumerate(data):
        close(r.area, AREA/c.bins, "strip area")
        close(r.refined, 1. if c.reduced else 1.-c.changed(j % c.bins), "X coverage")
        if min(r.normal, r.spanwise, r.x_gradient, r.z_gradient) < 0:
            raise ValueError("Negative peak")
    impulse = math.fsum(r.area * r.applied for r in data)*END/(AREA*c.steps)
    close(impulse, summary["mean_impulse_pa_s"], "wall impulse")


def parse(lines):
    """Accept a single-threaded Rust test log, including its harness prefix."""
    current, data = None, []
    seen = set()
    for line in lines:
        if "test result: FAILED" in line or "panicked at" in line:
            raise ValueError("Failed Rust plate run")
        text = line.rpartition(" ... ")[2].strip()
        kind, _, content = text.partition(" ")
        if kind not in ("BAND", "BUDGET"):
            continue
        fields = content.split(",")
        if len(fields) != (18 if kind == "BAND" else 19):
            raise ValueError("Wrong number of plate fields")
        c = Case(int(fields[0]), int(fields[1]), float(fields[2]), *map(int, fields[3:7]))
        if (c.group not in GROUPS or c.wet not in WET or c.axis not in (0, 2)
                or (c.width, c.reduced) not in c.variants()):
            raise ValueError(f"Unexpected test configuration {c}")
        if c in seen or current not in (None, c):
            raise ValueError(f"Duplicate or interleaved test {c}")
        current = c
        values = list(map(float, fields[7:]))
        if not all(map(math.isfinite, values)):
            raise ValueError("Nonfinite plate result")
        if kind == "BAND":
            step, i = divmod(len(data), c.bins)
            if values[:2] != [step+1, i]:
                raise ValueError("Incorrect step or bin")
            data.append(Sample(*values[2:]))
        else:
            summary = dict(zip(BUDGET, values, strict=True))
            validate(c, summary, data)
            seen.add(c)
            yield c, summary, data
            current, data = None, []
    if current is not None or not seen:
        raise ValueError("Incomplete plate log")


@lru_cache(maxsize=None)
def reference(n, wet, steps):
    times = [i*END/steps for i in range(steps+1)]
    impulses = list(map(cumulative_impulse_pa_s, times))
    stress = [(b-a)*steps/END for a, b in zip(impulses, impulses[1:])]
    speed = [cell_average_m_s(t, 0., wet/n) for t in times[1:]]
    return stress, speed


def profile(c, samples, i):
    rows = samples[i::c.bins]
    dt = END/c.steps
    rising = dt*math.fsum(r.applied for r in rows[:c.steps//2])
    hold = dt*math.fsum(r.applied for r in rows[c.steps//2:])
    stress, speed = reference(c.normal, c.wet, c.steps)
    shear_sq = math.fsum((r.applied-s)**2 for r, s in zip(rows, stress, strict=True))
    speed_sq = math.fsum((r.speed-u)**2 for r, u in zip(rows, speed, strict=True))
    return dict(bin=i, center_m=(i+.5)/c.lateral-.125, changed=c.changed(i),
                ramp_error=rising/RISING-1, hold_error=hold/HOLD-1,
                impulse_error=(rising+hold)/TOTAL-1, endpoint_error=rows[-1].endpoint/shear_pa(END)-1,
                rms_shear_error=math.sqrt(shear_sq/math.fsum(s*s for s in stress)),
                rms_speed_error=math.sqrt(speed_sq/math.fsum(u*u for u in speed)),
                peak_normal_m_s=max(r.normal for r in rows), peak_spanwise_m_s=max(r.spanwise for r in rows),
                peak_x_gradient_s_inv=max(r.x_gradient for r in rows),
                peak_z_gradient_s_inv=max(r.z_gradient for r in rows))


def summarize(c, budget, profiles):
    means = {}
    for field in profiles[0]:
        values = [r[field] for r in profiles]
        if field.startswith("peak"):
            means[field] = max(values)
        elif field.startswith("rms"):
            means[field] = math.sqrt(math.fsum(v*v for v in values)/c.bins)
        elif field.endswith("error"):
            means[field] = math.fsum(values)/c.bins
    means["peak_abs_impulse_error"] = max(abs(r["impulse_error"]) for r in profiles)
    # A half-covered X cell belongs to the transition. Keep unchanged
    # shoulders separate so that opposite signs cannot hide spillover.
    for name, changed in (("band", True), ("shoulder", False)):
        part = [r["impulse_error"] for r in profiles if bool(r["changed"]) == changed]
        means[name+"_bins"] = len(part)
        means[name+"_impulse_error"] = math.fsum(part)/len(part) if part else None
    return dict(**vars(c), **budget, **means)


def analyse(paths, *, profiles=False):
    cases = {}
    for path in paths:
        with Path(path).open() as stream:
            for c, budget, data in parse(stream):
                if c in cases:
                    raise ValueError("Duplicated run")
                cases[c] = budget, [profile(c, data, i) for i in range(c.bins)]
    output = []
    for c, (budget, bins) in sorted(cases.items()):
        for width, reduced in c.variants():
            other = Case(c.normal, c.lateral, c.wet, c.steps, c.axis, width, reduced)
            if other not in cases:
                raise ValueError(f"Missing matched case {other}")
            b = cases[other][0]
            if b["columns"] + b["omitted"] != budget["columns"] + budget["omitted"]:
                raise ValueError("Eligible column count changed")
            if width == c.width and b["omitted"] + b["reduced_columns"] != (
                    budget["omitted"] + budget["reduced_columns"]):
                raise ValueError("Band column count changed")
        if profiles:
            output.extend(dict(**vars(c), **row) for row in bins)
        else:
            output.append(summarize(c, budget, bins))
    return output


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", nargs="+", type=Path)
    parser.add_argument("--profiles", action="store_true")
    args = parser.parse_args()
    try:
        results = analyse(args.logs, profiles=args.profiles)
        writer = csv.DictWriter(sys.stdout, fieldnames=results[0])
        writer.writeheader()
        writer.writerows(results)
    except (OSError, ValueError, ArithmeticError) as error:
        parser.error(str(error))
