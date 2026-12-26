"""Linear waves on a box that floats in water of finite depth, in 2D.

    python3 -B tools/floating_box.py --period 1.2 --depth 0.4 --width 0.3 --draft 0.1

An independent reference for examples/voxel_float.rs without friction. The
velocity potential is a series of waves and decaying modes on both sides of the
box, and another series below it. Both match along the sides. Lengths in m, all
loads per metre of width. The box has its centre of mass at the still water
level unless --center says otherwise. Needs numpy.
"""

import argparse

import numpy as np

GRAVITY = 9.81


def wave_numbers(omega, depth, count):
    """The progressive wave number and those of `count` decaying modes."""
    nu = omega**2 / GRAVITY
    k = nu
    for _ in range(200):
        k = 0.5 * (k + nu / np.tanh(k * depth))
    decaying = []
    for n in range(1, count + 1):
        # kappa tan(kappa d) = -nu has one root in each of these intervals.
        low, high = (n - 0.5) * np.pi / depth * (1 + 1e-14), n * np.pi / depth
        for _ in range(200):
            mid = 0.5 * (low + high)
            if mid * np.tan(mid * depth) + nu < 0:
                low = mid
            else:
                high = mid
        decaying.append(0.5 * (low + high))
    return k, np.array(decaying)


class Box:
    """Waves e^(-i omega t) on a box from -half to half along x."""

    def __init__(self, period, depth, width, draft, center=None, modes=60):
        self.omega = 2 * np.pi / period
        self.depth, self.half, self.draft = depth, width / 2, draft
        self.gap = depth - draft
        self.center = depth if center is None else center
        self.modes = modes
        self.k, decaying = wave_numbers(self.omega, depth, modes)
        # Exponents along x and wave numbers across y of all outer modes.
        self.alpha = np.concatenate([[-1j * self.k], decaying])
        self.beta = np.concatenate([[1j * self.k], decaying.astype(complex)])
        self._quadrature()

    def _quadrature(self):
        node, weight = np.polynomial.legendre.leggauss(6 * self.modes)
        # Nodes gather at the corner, where the speed has no bound.
        turn = 0.5 * np.pi * (node + 1) / 2
        side = 0.5 * np.pi / 2 * weight
        self.below = self.gap * np.sin(turn), self.gap * np.cos(turn) * side
        self.beside = (
            self.gap + self.draft * (1 - np.cos(turn)),
            self.draft * np.sin(turn) * side,
        )

    def outer(self, y):
        return np.cos(np.outer(self.beta, y))

    def solve(self, incident, motion):
        """Amplitudes on both sides and below for a unit `incident` potential or
        a unit speed in one `motion` (surge, heave or pitch)."""
        m, b, s = self.modes, self.half, self.gap
        y, w = self.below
        z, v = self.beside
        n = m + 1
        rows = np.arange(m + 1) * np.pi / s
        inner = np.cos(np.outer(rows, y))
        f, g = self.outer(y), self.outer(z)
        norm = (f * f) @ w + (g * g) @ v
        cross = (inner * w) @ f.T  # inner by outer
        size = np.where(np.arange(n) == 0, s, s / 2)
        surge, heave, pitch = (float(motion == name) for name in ("surge", "heave", "pitch"))
        # Known part below the box, for a given speed of its bottom.
        known, known_x = [], []
        for x in (-b, b):
            known.append(
                heave * (y**2 - x**2) / (2 * s) + pitch * (x * y**2 - x**3 / 3) / (2 * s)
            )
            known_x.append(-heave * x / s + pitch * (y**2 - x**2) / (2 * s))
        wall = surge - pitch * (z - self.center)
        # Unknowns: left, right, even below, odd below.
        a = np.zeros((4 * n, 4 * n), complex)
        r = np.zeros(4 * n, complex)
        with np.errstate(divide="ignore", invalid="ignore"):
            slope_even = rows * np.tanh(rows * b)
            slope_odd = np.where(rows > 0, rows / np.tanh(rows * b), 1 / b)
        for side, (x, sign) in enumerate(((-b, -1), (b, 1))):
            out = side * n
            # The potential is continuous below the corner.
            at = np.arange(n)
            a[side * n : (side + 1) * n, out : out + n] = cross
            a[side * n + at, 2 * n + at] = -size
            a[side * n + at, 3 * n + at] = -sign * size
            r[side * n : (side + 1) * n] = (inner * w) @ known[side]
            if side == 0 and incident:
                r[side * n : (side + 1) * n] -= cross[:, 0]
            # The speed along x is that below the box or of its side.
            row = (2 + side) * n
            a[row + at, out + at] = -sign * self.alpha * norm
            a[row : row + n, 2 * n : 3 * n] = -(cross.T * slope_even) * sign
            a[row : row + n, 3 * n : 4 * n] = -(cross.T * slope_odd)
            r[row : row + n] = (f * w) @ known_x[side] + (g * v) @ wall
            if side == 0 and incident:
                r[row] -= 1j * self.k * norm[0]
        x = np.linalg.solve(a, r)
        return x.reshape(4, n), incident, (heave, pitch)

    def loads(self, solution):
        """Surge, heave and pitch loads over -i omega density."""
        (left, right, even, odd), incident, (heave, pitch) = solution
        z, v = self.beside
        g = self.outer(z)
        sides = [left @ g + incident * g[0], right @ g]
        jump = (sides[0] - sides[1]) * v
        node, weight = np.polynomial.legendre.leggauss(400)
        # Nodes gather at both corners.
        x = self.half * np.sin(0.5 * np.pi * node)
        w = self.half * 0.5 * np.pi * np.cos(0.5 * np.pi * node) * weight
        s = self.gap
        rows = np.arange(1, self.modes + 1) * np.pi / s
        far = np.exp(rows[:, None] * (np.abs(x) - self.half))
        past = np.exp(-2 * rows[:, None] * np.abs(x))
        end = np.exp(-2 * rows * self.half)[:, None]
        cosh, sinh = far * (1 + past) / (1 + end), np.sign(x) * far * (1 - past) / (1 - end)
        sign = (-1.0) ** np.arange(1, self.modes + 1)
        phi = even[0] + odd[0] * x / self.half
        phi = phi + (even[1:] * sign) @ cosh + (odd[1:] * sign) @ sinh
        phi = phi + heave * (s**2 - x**2) / (2 * s) + pitch * (x * s**2 - x**3 / 3) / (2 * s)
        phi = phi * w
        # The pressure is i omega density phi. Moments act about the centre.
        return -np.array(
            [jump.sum(), phi.sum(), (x * phi).sum() - ((z - self.center) * jump).sum()]
        )

    def respond(self, density, mass, inertia, free=(True, True, True)):
        """Motion by unit wave amplitude: complex surge and heave, pitch in 1/m,
        then the complex shares of the amplitude that return and that pass."""
        names = ("surge", "heave", "pitch")
        scatter = self.solve(1, None)
        radiate = [self.solve(0, name) for name in names]
        factor = -1j * self.omega * density
        force = factor * self.loads(scatter)
        added = np.array([factor * self.loads(s) for s in radiate]).T
        volume = 2 * self.half * self.draft
        lever = (self.depth - self.draft / 2) - self.center
        stiffness = density * GRAVITY * np.diag(
            [0, 2 * self.half, (2 * self.half) ** 3 / 12 + volume * lever]
        )
        inertia = np.diag([mass, mass, inertia])
        # Speed is -i omega times the motion.
        matrix = -self.omega**2 * inertia + stiffness + 1j * self.omega * added
        on = np.flatnonzero(free)
        motion = np.zeros(3, complex)
        motion[on] = np.linalg.solve(matrix[np.ix_(on, on)], force[on])
        speed = -1j * self.omega * motion
        left = scatter[0][0][0] + sum(v * s[0][0][0] for v, s in zip(speed, radiate))
        right = scatter[0][1][0] + sum(v * s[0][1][0] for v, s in zip(speed, radiate))
        # Surface height by unit potential.
        height = 1j * self.omega / GRAVITY * np.cosh(self.k * self.depth)
        return motion / height, left, right, added

    def drift_force(self, density, amplitude, returned):
        """Mean force of the waves if none of their energy is lost."""
        double = 2 * self.k * self.depth
        depth = 1 + double / np.sinh(double)
        return density * GRAVITY * amplitude**2 / 2 * depth * abs(returned) ** 2

    def between(self, returned, distance):
        """Factor on the waves that meet the box once a wall at `distance` in
        front of its centre has sent the returned waves back many times."""
        path = 2 * self.k * (distance - self.half)
        return 1 / (1 - returned * np.exp(1j * path))


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--period", type=float, default=1.2)
    parser.add_argument("--depth", type=float, default=0.4)
    parser.add_argument("--width", type=float, default=0.3)
    parser.add_argument("--draft", type=float, default=0.1)
    parser.add_argument("--center", type=float)
    parser.add_argument("--inertia", type=float, default=0.3775, help="kg m2 per m")
    parser.add_argument("--density", type=float, default=998.2)
    parser.add_argument("--height", type=float, default=0.04, help="of the waves")
    parser.add_argument("--modes", type=int, default=60)
    parser.add_argument("--piston", type=float, help="distance to the box centre in m")
    a = parser.parse_args()
    box = Box(a.period, a.depth, a.width, a.draft, a.center, a.modes)
    mass = a.density * a.width * a.draft
    motion, back, on, _ = box.respond(a.density, mass, a.inertia)
    surge, heave, pitch = np.abs(motion) * a.height
    print(f"wave length {2 * np.pi / box.k:.4f} m")
    print(f"surge {1e3 * surge:.1f} mm, heave {1e3 * heave:.1f} mm, ", end="")
    print(f"pitch {np.degrees(pitch):.2f} degrees from peak to peak")
    if a.piston is not None:
        surge, heave, pitch = np.array([surge, heave, pitch]) * abs(box.between(back, a.piston))
        print(f"with waves sent back by the piston: surge {1e3 * surge:.1f} mm, ", end="")
        print(f"heave {1e3 * heave:.1f} mm, pitch {np.degrees(pitch):.2f} degrees")
    back, on = abs(back), abs(on)
    print(f"free: returned {back:.4f}, passed {on:.4f}, sum of squares {back**2 + on**2:.6f}")
    print(f"mean force {box.drift_force(a.density, a.height / 2, back):.4f} N/m")
    _, back, on, _ = box.respond(a.density, mass, a.inertia, (False,) * 3)
    back, on = abs(back), abs(on)
    print(f"held: returned {back:.4f}, passed {on:.4f}, sum of squares {back**2 + on**2:.6f}")
    print(f"mean force {box.drift_force(a.density, a.height / 2, back):.4f} N/m")


if __name__ == "__main__":
    main()
