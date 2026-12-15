"""Resolved velocity moments at the measured heights of a graded growth run.

Use equal weights on integer-second snapshots and on the periodic planes.
The same population covariance has two decompositions. The first adds
the time mean of within-snapshot span covariance (span) to the covariance
over time of the instantaneous span means (temporal). The second adds the
covariance of plane time means across the span (stationary) to the mean
of each plane's covariance over time (plane_time).

The stationary part can include imposed inlet structure. Combined shear
adds the negative resolved covariance to modeled shear at unit density.
These sampled products must not be added to the solver's advective flux,
which already transports the resolved field.
"""

from contextlib import ExitStack
from dataclasses import dataclass
from itertools import pairwise
import math
from pathlib import Path

import backstep_growth as growth
from backstep_compare import sampler
import graded_backstep_compare as graded
import graded_balance as balance

SPAN = "step,time,x,j,y,k,u,v"
COMPONENTS = ("u2", "v2", "uv")


def close(x, y):
    return math.isclose(x, y, rel_tol=1e-12, abs_tol=1e-14)


@dataclass
class Moments:
    """Accumulate central products without subtracting large raw moments."""

    n: int = 0
    u: float = 0.0
    v: float = 0.0
    uu: float = 0.0
    vv: float = 0.0
    uv: float = 0.0

    def add(self, u, v):
        self.n += 1
        du, dv = u - self.u, v - self.v
        self.u += du / self.n
        self.v += dv / self.n
        weight = (self.n - 1) / self.n
        self.uu += weight * du * du
        self.vv += weight * dv * dv
        self.uv += weight * du * dv

    def covariance(self):
        return self.uu / self.n, self.vv / self.n, self.uv / self.n


class History:
    """Moments for one measured position, with fixed storage per plane."""

    def __init__(self, nz):
        self.planes = [Moments() for _ in range(nz)]
        self.temporal = Moments()
        self.span = [0.0] * 3

    def add(self, y, traces):
        snapshot = Moments()
        for plane, (u, v) in zip(self.planes, traces, strict=True):
            pair = u(y), v(y)
            plane.add(*pair)
            snapshot.add(*pair)
        self.temporal.add(snapshot.u, snapshot.v)
        for i, value in enumerate(snapshot.covariance()):
            self.span[i] += value

    def result(self, point):
        t = self.temporal
        if not close(t.u, point["u"]) or not close(t.v, point["v"]):
            raise ValueError("Resolved window mean disagrees with growth profile")
        stationary = Moments()
        for plane in self.planes:
            stationary.add(plane.u, plane.v)
        within = zip(*(p.covariance() for p in self.planes), strict=True)
        parts = dict(
            span=[s / t.n for s in self.span],
            temporal=t.covariance(),
            stationary=stationary.covariance(),
            plane_time=[math.fsum(values) / stationary.n for values in within],
        )
        result = {}
        for i, name in enumerate(COMPONENTS):
            for part, values in parts.items():
                result[f"{part}_{name}"] = values[i]
            total = parts["span"][i] + parts["temporal"][i]
            if not close(total, parts["stationary"][i] + parts["plane_time"][i]):
                raise ValueError(f"Inconsistent resolved {name} decomposition")
            result[f"resolved_{name}"] = total
        shear = -result["resolved_uv"]
        combined = point["modeled_pa"] + shear
        result.update(
            resolved_shear_pa=shear,
            combined_shear_pa=combined,
            combined_shear_error_pa=combined - point["measured_shear_pa"],
            combined_total_pa=combined + point["mean_advection_pa"],
        )
        if not all(map(math.isfinite, result.values())):
            raise ValueError("Nonfinite resolved velocity moments")
        return result


def position(row):
    return int(row[0]), float(row[1]), float(row[2]), int(row[3]), float(row[4])


def traces(profiles, span, case, centres, step, time, x):
    """Check all native heights, including those outside measured coverage."""
    planes = [([], []) for _ in range(case.nz)]
    start = case.height if x == 0 else 0
    for j, y in enumerate(centres[start:], start):
        row = graded.record(profiles, graded.PROFILES)
        if step is None:
            step = int(row[0])
        expected = step, time, x, j, y
        if position(row) != expected:
            raise ValueError(f"Invalid growth profile at t={time}, x={x}, j={j}")
        mean = graded.numbers(row[5:])
        for k, (u, v) in enumerate(planes):
            if span is None:
                a, b = mean
            else:
                r = graded.record(span, SPAN)
                if position(r) != expected or int(r[5]) != k:
                    raise ValueError(
                        f"Invalid span position at t={time}, x={x}, j={j}, k={k}"
                    )
                a, b = graded.numbers(r[6:])
            u.append((y, a))
            v.append((y, b))
        if span is not None:
            for d in range(2):
                value = math.fsum(p[d][-1][1] for p in planes) / case.nz
                if not close(value, mean[d]):
                    raise ValueError(
                        f"Span mean disagrees with growth profile at t={time}, x={x}, j={j}"
                    )
    return step, [(sampler(u), sampler(v)) for u, v in planes]


def scores(points, values):
    curve = growth.metrics(
        (p["y"], p["u"], p["v"], r["combined_shear_pa"])
        for p, r in zip(points, values, strict=True)
    )
    result = {"combined_" + name: curve[name] for name in ("peak_shear_pa", "peak_y_h")}

    def rms(errors):
        return math.hypot(*errors) / math.sqrt(len(points))

    result.update(
        combined_shear_rmse_pa=rms(r["combined_shear_error_pa"] for r in values),
        combined_total_rmse_pa=rms(
            r["combined_total_pa"] - p["measured_total_pa"]
            for p, r in zip(points, values, strict=True)
        ),
        resolved_shear_rms_pa=rms(r["resolved_shear_pa"] for r in values),
    )
    lip = next((r for p, r in zip(points, values, strict=True) if p["y"] == 1), None)
    for name in values[0]:
        result["lip_" + name] = lip[name] if lip else None
    return result


def enrich(directory, summaries, samples):
    """Extend rows from graded_growth_compare after checking the complete run."""
    directory = Path(directory)
    mesh, faces, _ = balance.configuration(directory)
    case = graded.Case(directory=directory, **mesh)
    centres = [(a + b) / 2 for a, b in pairwise(faces)]
    window = summaries[0]["end_s"] if summaries else 0
    if type(window) is not int or window < 1 or case.samples % window:
        raise ValueError("Incomplete growth windows")
    path = case.directory / "growth_span.csv"
    if case.nz == 1 and path.exists():
        raise ValueError("Unexpected growth_span.csv for a single plane")
    heights = {x: growth.UPPER if x == 0 else growth.HEIGHTS for x in growth.STATIONS}
    summary_updates, point_updates = [], []
    with ExitStack() as stack:
        source = stack.enter_context(
            (case.directory / "growth_profiles.csv").open(newline="")
        )
        profiles = graded.table(source, graded.PROFILES)
        span = None
        if case.nz > 1:
            span = graded.table(stack.enter_context(path.open(newline="")), SPAN)
        previous = 0
        for time in range(1, case.samples + 1):
            if (time - 1) % window == 0:
                start = time - 1
                first = previous + 1
                histories = {
                    (x, y): History(case.nz) for x, ys in heights.items() for y in ys
                }
            step = None
            for x, ys in heights.items():
                step, fields = traces(profiles, span, case, centres, step, time, x)
                for y in ys:
                    histories[x, y].add(y, fields)
            if not previous < step < 2**64:
                raise ValueError("Invalid growth snapshot clock")
            previous = step
            if time % window:
                continue
            for x, ys in heights.items():
                index = len(point_updates)
                points = samples[index : index + len(ys)]
                summary = summaries[len(summary_updates) : len(summary_updates) + 1]
                expected = dict(
                    x=x,
                    start_s=start,
                    end_s=time,
                    first_step=first,
                    last_step=step,
                    nz=case.nz,
                )
                if (
                    not summary
                    or tuple(p["y"] for p in points) != ys
                    or any(
                        r[k] != v for r in summary + points for k, v in expected.items()
                    )
                ):
                    raise ValueError(f"Incomplete growth comparison at t={time}, x={x}")
                values = [histories[x, p["y"]].result(p) for p in points]
                point_updates.extend(values)
                summary_updates.append(scores(points, values))
        if next(profiles, None) is not None or (
            span is not None and next(span, None) is not None
        ):
            raise ValueError("Extra growth profile or span records")
    if len(summary_updates) != len(summaries) or len(point_updates) != len(samples):
        raise ValueError("Extra growth comparison rows")
    for rows, updates in ((summaries, summary_updates), (samples, point_updates)):
        for row, extra in zip(rows, updates, strict=True):
            row.update(extra)
