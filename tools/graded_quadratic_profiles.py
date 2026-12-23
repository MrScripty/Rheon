"""Check pointwise stress diagnostics on single-plane graded step histories.

The solver evaluates the complete 3D tensors. For these planar flows the
three eigenvalues, work, and two observable stresses have closed forms.
Compare each native sample before any interpolation or averaging.
"""

from bisect import bisect_left
from itertools import pairwise
import math

import backstep_growth as growth
import backstep_quadratic as law
import graded_backstep_compare as graded
import graded_balance as balance
from graded_wake_study import schedule

HEADER = (
    "step,time,x,i,j,y,plane,k,omega,nu_t,ux,uy,uz,vx,vy,vz,wx,wy,wz,"
    "linear_n,linear_s,linear_scale,linear_production,qcr_n,qcr_s,qcr_scale,qcr_production"
)
MODELS = ("linear", "qcr")


def check(actual, expected, label):
    if not math.isfinite(expected) or not math.isclose(
        actual, expected, rel_tol=2e-11, abs_tol=2e-14
    ):
        raise ValueError(f"Incorrect {label}: {actual} vs {expected}")


def predict(g, energy, nu):
    """(N,S), radial PSD fraction and positive deviatoric work, both laws."""
    ux, uy, vx, vy = g
    trace = ux + vy
    work = nu * ((ux - vy) ** 2 + (uy + vx) ** 2 + trace**2 / 3)
    # The two eigenvalues in the plane are centre ± hypot(N,S).
    # Their sum fixes the third eigenvalue since the deviator is traceless.
    centre = -nu * trace / 3
    for dn, ds in law.directions(*g):
        n, s = nu * dn, nu * ds
        radius = max(math.hypot(n, s) - centre, 2 * centre)
        scale = min(1.0, (2 / 3) * energy / radius) if radius else 1.0
        yield n * scale, s * scale, scale, work * scale


def native(values, x, y):
    energy, omega, nu, ux, uy, uz, vx, vy, vz, wx, wy, wz, *fields = values
    if (
        energy < 0
        or omega <= 0
        or nu < 0
        or (nu == 0) != (energy == 0)
        or any((uz, vz, wx, wy, wz))
        or abs(ux + vy) > 1e-7
    ):
        raise ValueError("Invalid planar SST state")
    # Distance to the floor, step or roof at this cell centre.
    d = min(9 - y, y, math.hypot(max(x, 0), max(y - 1, 0)))
    if d <= 0:
        raise ValueError("Stress inside a wall")
    f2 = math.tanh(
        max(2 * math.sqrt(energy) / (0.09 * omega * d), 500 / (36000 * omega * d * d))
        ** 2
    )
    strain = math.hypot(math.sqrt(2) * ux, math.sqrt(2) * vy, uy + vx)
    expected = energy / max(omega, f2 * strain / 0.31)
    check(nu, expected, "eddy viscosity")
    g = ux, uy, vx, vy
    for name, offset, prediction in zip(
        MODELS, (0, 4), predict(g, energy, nu), strict=True
    ):
        if not 0 <= fields[offset + 2] <= 1 or fields[offset + 3] < 0:
            raise ValueError("Invalid realizability fraction or power")
        for actual, target in zip(fields[offset : offset + 4], prediction, strict=True):
            check(actual, target, name + " stress, scale or power")
    return energy, nu, uy, fields


def station(rows, velocities, step, time, x, centres, mesh):
    face = int((4 + x) * mesh["x_per_h"])
    start = mesh["height"] if x == 0 else 0
    levels, u, slope = {}, {}, {}
    for j in range(start, mesh["ny"]):
        y = centres[j]
        v = graded.record(velocities, graded.PROFILES)
        if (int(v[0]), float(v[1]), float(v[2]), int(v[3]), float(v[4])) != (
            step,
            time,
            x,
            j,
            y,
        ):
            raise ValueError("Wrong velocity location or clock")
        u[j], _ = graded.numbers(v[5:])
        pair = []
        for i in (face - 1, face):
            raw = graded.record(rows, HEADER)
            at = (
                int(raw[0]),
                float(raw[1]),
                float(raw[2]),
                int(raw[3]),
                int(raw[4]),
                float(raw[5]),
                int(raw[6]),
            )
            if at != (step, time, x, i, j, y, 0):
                raise ValueError(f"Unexpected stress sample {at}")
            xc = (i + 0.5) / mesh["x_per_h"] - 4
            pair.append(native(graded.numbers(raw[7:]), xc, y))
        slope[j] = 0.5 * (pair[0][2] + pair[1][2])
        levels[j] = pair
    # At the lip the two columns have different lower boundaries.
    for j in range(start + 1, mesh["ny"] - 1):
        gradient = 0.5 * (
            (u[j] - u[j - 1]) / (centres[j] - centres[j - 1])
            + (u[j + 1] - u[j]) / (centres[j + 1] - centres[j])
        )
        if not math.isclose(slope[j], gradient, abs_tol=1e-11, rel_tol=1e-11):
            raise ValueError(f"Gradient and profile disagree at x={x}, j={j}, t={time}")
    return levels


def samples(y, centres, levels):
    """Linear weights at the matched height, equal weights across the two columns."""
    index = bisect_left(centres, y)
    if index == len(centres) or y < centres[0]:
        raise ValueError("Uncovered stress height")
    if centres[index] == y:
        for p in levels[index]:
            yield 0.5, p
        return
    frac = (y - centres[index - 1]) / (centres[index] - centres[index - 1])
    for j, weight in ((index - 1, 1 - frac), (index, frac)):
        for p in levels[j]:
            yield 0.5 * weight, p


def accumulate(point, avg, weight, data):
    k, nu, _, raw = data
    gradient = tuple(point[key] for key in ("ux", "uy", "vx", "vy"))
    avg["k"] += weight * k
    avg["nu_t"] += weight * nu
    for name, off, adjacent in zip(
        MODELS, (0, 4), predict(gradient, k, nu), strict=True
    ):
        for prefix, values in (("", raw[off : off + 4]), ("holdout_", adjacent)):
            for quantity, value in zip(
                ("n", "s", "scale", "production"), values, strict=True
            ):
                avg[prefix + name + "_" + quantity] += weight * value
            avg[prefix + name + "_limited"] += weight * (values[2] < 1 - 1e-12)


def average(directory, run, holdout):
    """Keep the local and withheld-gradient estimates on identical quadrature."""
    from collections import defaultdict

    mesh, faces, _ = balance.configuration(directory)
    if mesh["nz"] != 1 or mesh["samples"] != 120 or mesh["x_per_h"] != run.x:
        raise ValueError("Expected a single-plane study history")
    centres = [0.5 * (a + b) for a, b in pairwise(faces)]
    targets = defaultdict(list)
    for point in holdout:
        targets[point["x"]].append(point)
    means = defaultdict(lambda: defaultdict(float))
    with (
        (directory / "point_stress.csv").open(newline="") as raw,
        (directory / "growth_profiles.csv").open(newline="") as velocity,
    ):
        rows = graded.table(raw, HEADER)
        profiles = graded.table(velocity, graded.PROFILES)
        for step, time, _ in schedule(run.half):
            if not time.is_integer():
                continue
            end = 40 * math.ceil(time / 40)
            for x in growth.STATIONS:
                levels = station(rows, profiles, step, time, x, centres, mesh)
                for point in targets[x]:
                    y = point["y"]
                    avg = means[end, x, y]
                    for weight, data in samples(y, centres, levels):
                        accumulate(point, avg, weight / 40, data)
        if next(rows, None) is not None or next(profiles, None) is not None:
            raise ValueError("Extra stress or velocity data")
    return dict(means)
