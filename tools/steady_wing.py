"""Steady laminar flow around a NACA 0012 wing section in an endless stream.

    python3 -B tools/steady_wing.py --degrees 8 --grids 160x100 320x200 480x300

An independent reference for examples/voxel_wing.rs. Chord, speed and density
are 1. The grid fits the wing exactly:

- A Karman-Trefftz map removes the corner at the tail. Theodorsen's iteration
  maps the smooth outline that remains to the unit circle.
- The unknowns are the stream function and the vorticity at the nodes of the
  plane (log r, angle). Nodes gather at the tail and the wake.
- Newton's method solves both equations at once, with no flow through the wall,
  no slip and a pressure that has one value at each point of the wall. This
  last condition sets the lift.

The errors fall with the square of the spacing. The last line extrapolates the
two finest grids. Needs numpy and scipy.
"""

import argparse
import dataclasses

import numpy as np
from scipy.interpolate import RegularGridInterpolator
import scipy.sparse as sparse
from scipy.sparse.linalg import splu

THICKNESS = 0.12
COEFFICIENTS = (0.2969, -0.126, -0.3516, 0.2843, -0.1036)
# The slope of the outline at the tail for a thickness of 0.2.
TAIL_SLOPE = 0.24225
TERMS = 400
# How strongly nodes gather around the tail, from 0 to below 1.
CLUSTER = 0.9
CONTINUATION = (20, 60, 150, 300)


def half_thickness(x):
    a, b, c, d, e = COEFFICIENTS
    series = a * np.sqrt(x) + b * x + c * x**2 + d * x**3 + e * x**4
    return 5 * THICKNESS * series


class Section:
    """The map from the outside of the unit circle to that of the wing."""

    def __init__(self):
        wedge = 2 * np.arctan(5 * THICKNESS * TAIL_SLOPE)
        self.power = 2 - wedge / np.pi
        # The map is singular at the tail and between the nose and its centre
        # of curvature.
        self.tail, self.inner = 1.0, 0.5 * 1.1019 * THICKNESS**2
        self.corner = (self.tail - self.inner) / self.power
        s = np.linspace(0, np.pi, 20001)[1:]
        x = 0.5 * (1 + np.cos(s))
        x[-1] = 0
        upper = x + 1j * np.maximum(half_thickness(x), 0)
        q = ((upper - self.tail) / (upper - self.inner)) ** (1 / self.power)
        smooth = np.concatenate([[self.corner], self.corner / (1 - q)])
        self.center = 0.5 * (smooth[0].real + smooth[-1].real)
        self._fit_circle(smooth - self.center)

    def _fit_circle(self, outline):
        angle = np.unwrap(np.angle(outline))
        angle[0], angle[-1] = 0, np.pi
        radius = np.log(np.abs(outline))

        def log_radius(t):
            t = np.mod(t, 2 * np.pi)
            return np.interp(np.where(t > np.pi, 2 * np.pi - t, t), angle, radius)

        n = 4096
        on_circle = 2 * np.pi * np.arange(n) / n
        sign = np.sign(np.fft.fftfreq(n))
        theta = on_circle.copy()
        for _ in range(500):
            series = np.fft.fft(log_radius(theta))
            change = on_circle + np.fft.ifft(1j * sign * series).real - theta
            theta += 0.7 * change
            if np.abs(change).max() < 1e-13:
                break
        else:
            raise ArithmeticError("the map to the circle did not converge")
        series = np.fft.fft(log_radius(theta)) / n
        self.mean = series[0].real
        self.terms = 2 * np.conj(series[1 : TERMS + 1])

    def points(self, zeta):
        """Positions, and their derivatives by the logarithm of `zeta`."""
        value, slope = np.zeros_like(zeta), np.zeros_like(zeta)
        inverse, power = 1 / zeta, np.ones_like(zeta)
        for j, term in enumerate(self.terms, 1):
            power = power * inverse
            value += term * power
            slope -= j * term * power
        ring = zeta * np.exp(self.mean + value)
        w = ring + self.center
        p = np.exp(self.power * np.log((w - self.corner) / w))
        dp = self.power * p * (1 / (w - self.corner) - 1 / w)
        z = (self.tail - self.inner * p) / (1 - p)
        dz = (self.tail - self.inner) / (1 - p) ** 2 * dp
        return z, dz * ring * (1 + slope)


@dataclasses.dataclass
class Flow:
    grid: tuple
    values: np.ndarray
    drag: float
    friction: float
    lift: float
    iterations: int


class System:
    """Entries of a sparse matrix by row, column and value."""

    def __init__(self):
        self.entries = ([], [], [])

    def add(self, rows, columns, values):
        values = np.broadcast_to(values, rows.shape).astype(float)
        for part, item in zip(self.entries, (rows, columns, values)):
            part.append(item)

    def solve(self, right, size):
        rows, columns, values = map(np.concatenate, self.entries)
        matrix = sparse.csc_matrix((values, (rows, columns)), shape=(size, size))
        return splu(matrix).solve(right)


def solve(section, degrees, reynolds, grid, far, start=None):
    """Newton's method from `start` or from a flow without circulation."""
    around, outward = grid
    turn = np.exp(-1j * np.radians(degrees))
    s = 2 * np.pi * (np.arange(around) + 0.5) / around
    angle = s - CLUSTER * np.sin(s)
    edges = 2 * np.pi * np.arange(around + 1) / around
    edges = edges - CLUSTER * np.sin(edges)
    width = np.diff(edges)
    gap = np.diff(np.append(angle, angle[0] + 2 * np.pi))
    depth = np.linspace(0, far, outward + 1)
    h = depth[1]
    plane = depth[None, :] + 1j * angle[:, None]
    z, dz = section.points(np.exp(plane))
    area = np.abs(dz) ** 2
    stream = np.imag(turn * z)

    n = around * (outward + 1)
    size = 2 * n + 1
    if start is None:
        start = np.zeros(size)
        start[:n] = (stream * (1 - np.exp(-2 * depth))).ravel()
    x = start.copy()

    def node(i, j):
        return (i % around) * (outward + 1) + j

    i, j = (v.ravel() for v in np.mgrid[0:around, 1:outward])
    up, down = gap[i], gap[i - 1]
    both = up + down
    bend = (2 / (down * both), -2 / (up * down), 2 / (up * both))
    tilt = (-up / (down * both), (up - down) / (up * down), down / (up * both))
    beside = [node(i - 1, j), node(i, j), node(i + 1, j)]
    mid, below, above = beside[1], node(i, j - 1), node(i, j + 1)
    ring = np.arange(around)
    wall, rim = node(ring, 0), node(ring, outward)
    leaves = np.real(turn * dz[:, -1]) > 0
    one_sided = ((-1.5 / h, 0), (2 / h, 1), (-0.5 / h, 2))

    for iteration in range(1, 41):
        system, g = System(), np.zeros(size)
        psi, omega = x[:n], x[n : 2 * n]

        def across(v):
            return sum(c * v[at] for c, at in zip(tilt, beside))

        def along(v):
            return (v[above] - v[below]) / (2 * h)

        def laplacian(v):
            second = (v[below] - 2 * v[mid] + v[above]) / h**2
            return sum(c * v[at] for c, at in zip(bend, beside)) + second

        # The vorticity is minus the Laplacian of the stream function.
        g[mid] = laplacian(psi) + area[i, j] * omega[mid]
        for c, at in zip(bend, beside):
            system.add(mid, at, c)
        system.add(mid, mid, -2 / h**2)
        system.add(mid, below, 1 / h**2)
        system.add(mid, above, 1 / h**2)
        system.add(mid, n + mid, area[i, j])
        # The flow carries the vorticity, and it diffuses.
        row = n + mid
        pa, pr, wa, wr = across(psi), along(psi), across(omega), along(omega)
        g[row] = laplacian(omega) - reynolds * (pa * wr - pr * wa)
        for c, q, at in zip(bend, tilt, beside):
            system.add(row, n + at, c + reynolds * pr * q)
            system.add(row, at, -reynolds * wr * q)
        system.add(row, row, -2 / h**2)
        system.add(row, n + below, 1 / h**2 + reynolds * pa / (2 * h))
        system.add(row, n + above, 1 / h**2 - reynolds * pa / (2 * h))
        system.add(row, above, reynolds * wa / (2 * h))
        system.add(row, below, -reynolds * wa / (2 * h))
        # The wall is a stream line without slip.
        g[wall] = psi[wall]
        system.add(wall, wall, 1)
        row = n + wall
        first, second = node(ring, 1), node(ring, 2)
        g[row] = area[:, 0] * omega[wall]
        g[row] += (8 * psi[first] - psi[second]) / (2 * h**2)
        system.add(row, row, area[:, 0])
        system.add(row, first, 4 / h**2)
        system.add(row, second, -0.5 / h**2)
        # Far away the stream is uniform up to a constant.
        last = np.full(around, 2 * n)
        g[rim] = psi[rim] - stream[:, -1] - x[-1]
        system.add(rim, rim, 1)
        system.add(rim, last, -1)
        row = n + rim
        straight = omega[rim] - 2 * omega[rim - 1] + omega[rim - 2]
        g[row] = np.where(leaves, straight, omega[rim])
        system.add(row, row, 1)
        system.add(row, row - 1, np.where(leaves, -2, 0))
        system.add(row, row - 2, np.where(leaves, 1, 0))
        # The pressure returns to its value after a turn around the wall.
        for c, k in one_sided:
            g[-1] += c * np.sum(width * omega[node(ring, k)])
            system.add(last, n + node(ring, k), c * width)
        step = system.solve(-g, size)
        largest = np.abs(step[:n]).max()
        x += step * min(1, 2 / largest)
        if largest < 1e-9:
            break
    else:
        raise ArithmeticError("Newton's method did not converge")

    omega = x[n : 2 * n].reshape(around, outward + 1)
    slope = sum(c * omega[:, k] for c, k in one_sided)
    pressure = np.concatenate([[0], np.cumsum(slope * width)]) / reynolds
    pressure = 0.5 * (pressure[1:] + pressure[:-1])
    # The map is singular exactly at the tail.
    corners = np.where(np.isclose(edges % (2 * np.pi), 0), 1e-9, edges)
    sides = np.diff(section.points(np.exp(1j * corners))[0])
    normal = 2 * turn * np.sum(1j * pressure * sides)
    shear = 2 * turn * np.sum(omega[:, 0] / reynolds * sides)
    total = normal + shear
    return Flow(grid, x, total.real, shear.real, total.imag, iteration)


def refine(flow, grid):
    """The values of a flow at the nodes of another grid."""
    (a, b), (c, d) = flow.grid, grid
    n, m = a * (b + 1), c * (d + 1)
    out = np.zeros(2 * m + 1)
    out[-1] = flow.values[-1]
    known = ((np.arange(-3, a + 3) + 0.5) / a, np.arange(b + 1) / b)
    wanted = np.meshgrid((np.arange(c) + 0.5) / c, np.arange(d + 1) / d, indexing="ij")
    for k in range(2):
        v = flow.values[k * n : (k + 1) * n].reshape(a, b + 1)
        v = np.concatenate([v[-3:], v, v[:3]])
        at = RegularGridInterpolator(known, v)
        out[k * m : (k + 1) * m] = at(tuple(wanted)).ravel()
    return out


def study(section, degrees, reynolds, grids, far):
    """Flows on each grid, each started from the one before."""
    start = None
    for lower in (r for r in CONTINUATION if r < reynolds):
        start = solve(section, degrees, lower, grids[0], far, start).values
    flows = []
    for grid in grids:
        if flows:
            start = refine(flows[-1], grid)
        flows.append(solve(section, degrees, reynolds, grid, far, start))
        yield flows[-1]


def extrapolate(coarse, fine):
    """Values at zero spacing if errors fall with its square."""
    ratio = (fine.grid[0] / coarse.grid[0]) ** 2
    names = ("drag", "friction", "lift")
    return [
        getattr(fine, k) + (getattr(fine, k) - getattr(coarse, k)) / (ratio - 1)
        for k in names
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--degrees", type=float, default=8)
    parser.add_argument("--reynolds", type=float, default=500)
    parser.add_argument("--far", type=float, default=5, help="log of the outer radius")
    parser.add_argument("--grids", nargs="+", default=["160x100", "320x200"])
    args = parser.parse_args()
    grids = [tuple(map(int, g.split("x"))) for g in args.grids]
    flows = []
    for flow in study(Section(), args.degrees, args.reynolds, grids, args.far):
        flows.append(flow)
        name = "x".join(map(str, flow.grid))
        print(
            f"{name}: drag {flow.drag:.4f} (friction {flow.friction:.4f}), "
            f"lift {flow.lift:.4f}, {flow.iterations} iterations",
            flush=True,
        )
    if len(flows) > 1:
        drag, friction, lift = extrapolate(*flows[-2:])
        print(f"extrapolated: drag {drag:.4f} (friction {friction:.4f}), lift {lift:.4f}")


if __name__ == "__main__":
    main()
