"""Split the change in applied shear error into four signed contributions.

One plane only. Form products on the native edges before averaging or
interpolation. The decomposition is symmetric between the two runs. It
is an algebraic accounting of the change, not a causal intervention.
"""

from itertools import product
import math

import backstep_growth as growth
from backstep_compare import sampler
import graded_backstep_compare as graded
import graded_balance as balance
import graded_growth_compare as profiles
import graded_quadratic_study as frozen
from graded_shear_compare import SHEAR
from graded_wake_study import schedule

PARTS = ("quadratic_pa", "viscosity_pa", "du_dy_pa", "dv_dx_pa")


def changes(left, right):
    u, v, nu, _, s, *_ = left
    a, b, mu, _, t, *_ = right
    # Split the difference of products exactly using arithmetic means.
    # The edge viscosity includes any realizability reduction.
    direct = (t - mu * (a + b)) - (s - nu * (u + v))
    viscosity = (mu - nu) * 0.5 * (u + v + a + b)
    return direct, viscosity, (a - u) * 0.5 * (nu + mu), (b - v) * 0.5 * (nu + mu)


def average(linear, coupled, run):
    mesh, faces, _ = balance.configuration(linear)
    if (
        run.nz != 1
        or mesh["nz"] != 1
        or balance.configuration(coupled)[:2] != (mesh, faces)
    ):
        raise ValueError("Expected paired single-plane meshes")
    case = graded.metadata(linear)
    with (
        (linear / "growth_shear.csv").open(newline="") as a,
        (coupled / "growth_shear.csv").open(newline="") as b,
    ):
        traces = [graded.table(f, SHEAR) for f in (a, b)]
        for step, time, _ in schedule(run.half):
            if not time.is_integer():
                continue
            sample = {}
            for x in growth.STATIONS:
                start = case.height if x == 0 else 0
                left, right = [
                    profiles.edges(rows, case, step, time, x, faces, start, n == 1)
                    for n, rows in enumerate(traces)
                ]
                if x in frozen.STATIONS:
                    values = [
                        changes(lo, hi) for lo, hi in zip(left, right, strict=True)
                    ]
                    for key, column in zip(
                        PARTS, zip(*values, strict=True), strict=True
                    ):
                        sample[key, x] = list(column)
            count = (int(time) - 1) % 40 + 1
            if count == 1:
                mean = None
            mean = profiles.average(mean, sample, count)
            if count == 40:
                for x in frozen.STATIONS:
                    at = [
                        sampler(list(zip(faces[1:-1], mean[key, x], strict=True)))
                        for key in PARTS
                    ]
                    for y in frozen.HEIGHTS:
                        yield (int(time), x, y), tuple(fn(y) for fn in at)
        if any(next(r, None) is not None for r in traces):
            raise ValueError("Unexpected shear rows")


def check_change(row):
    change = row["coupled_rmse_pa"] - row["linear_rmse_pa"]
    parts = math.fsum(row[k] for k in PARTS)
    if not all(
        math.isclose(v, change, rel_tol=1e-11, abs_tol=1e-14)
        for v in (parts, row["change_pa"])
    ):
        raise ValueError("Applied shear error contributions do not close")


def contributions(group):
    # ||b||-||a|| = (b+a)·(b-a)/(||b||+||a||). Divide by sqrt(n)
    # for RMS. Preserve signs so the four contributions add to the change.
    a, b, parts = zip(*group, strict=True)
    n = math.sqrt(len(group))
    old, new = math.hypot(*a) / n, math.hypot(*b) / n
    denom = len(group) * (old + new)
    terms = {}
    for key, column in zip(PARTS, zip(*parts, strict=True), strict=True):
        dot = math.fsum((lo + hi) * v for lo, hi, v in zip(a, b, column, strict=True))
        terms[key] = dot / denom if denom else 0.0
    result = dict(
        count=len(group),
        linear_rmse_pa=old,
        coupled_rmse_pa=new,
        **terms,
        change_pa=new - old,
    )
    check_change(result)
    return result


def decompose(linear, coupled, run, base, trial):
    def keyed(data):
        return {(p["end_s"], p["x"], p["y"]): p for p in data}

    old, new = keyed(base), keyed(trial)
    delta = dict(average(linear, coupled, run))
    if set(delta) != set(product(frozen.WINDOWS, frozen.STATIONS, frozen.HEIGHTS)):
        raise ValueError("Incomplete matched shear window")
    for t in frozen.WINDOWS:
        rows = []
        for x in (*frozen.STATIONS, "all"):
            if x != "all":
                group = []
                for y in frozen.HEIGHTS:
                    key = (t, x, y)
                    a, b = old[key], new[key]
                    s = a["measured_shear_pa"]
                    diff = b["modeled_pa"] - a["modeled_pa"]
                    if b["measured_shear_pa"] != s or not math.isclose(
                        math.fsum(delta[key]), diff, rel_tol=1e-11, abs_tol=1e-14
                    ):
                        raise ValueError(f"Unmatched shear change at {key}")
                    group.append((a["modeled_pa"] - s, b["modeled_pa"] - s, delta[key]))
                rows.extend(group)
            else:
                group = rows
            yield dict(
                case=run.name, start_s=t - 40, end_s=t, x=x, **contributions(group)
            )
