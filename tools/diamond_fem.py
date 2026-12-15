"""Fitted Taylor–Hood reference for a square prism rotated by 45 degrees.

Map the strip 0 ≤ t ≤ 1 to y = h(x)t, where h is the piecewise linear
boundary of the lower half of the duct. Pressure is Q1 and each velocity
component Q2 in element coordinates. All forces and fluxes cover only the
lower half and one metre of span. The time integrator supplies reflection.
"""

import math

import numpy as np
from scipy.sparse import bmat, csr_matrix, hstack

from prism_fem import _assemble, _basis, _integral, _nodes


_RADIUS = math.sqrt(2) / 8


def _mesh(divisions, grading, center, obstacle):
    if type(divisions) is not int or not 2 <= divisions <= 32 or not 1 <= grading <= 4:
        raise ValueError("Expected divisions 2..32 and grading 1..4")

    def segment(lo, hi, count, reverse=False):
        t = np.arange(count * divisions) / (count * divisions)
        s = 1 - (1 - t) ** grading if reverse else t**grading
        return lo + (hi - lo) * s

    # Grade to both ends of each sloping face. The lower corner is shared.
    a, b = center - _RADIUS, center + _RADIUS
    x = np.r_[
        segment(0, a, 2, True),
        segment(a, (a + center) / 2, 1),
        segment((a + center) / 2, center, 1, True),
        segment(center, (b + center) / 2, 1),
        segment((b + center) / 2, b, 1, True),
        segment(b, 2, 3),
        2.0,
    ]
    t = np.r_[segment(0.0, 1.0, 2, True), 1.0]
    h = np.full_like(x, 0.5)
    if obstacle:
        h -= np.maximum(0.0, np.minimum(x - a, b - x))
    return x, t, h


def _mapped_nodes(x, t, h, i, j, degree):
    coords, cells = _nodes(x, t, i, j, degree)
    coords[:, 1] *= np.interp(coords[:, 0], x, h)
    return coords, cells


class Model:
    """Half-domain operators with no slip on the prism and slip on the duct.

    The free outlet has zero traction. The inlet prescribes uniform normal
    speed and supplies no tangential momentum. Index velocity by component,
    first X then Y. The solid and inlet index lists refer to X rows only.
    """

    def __init__(self, divisions, grading=2.5, *, shift_x=0.0, obstacle=True, mu=0.01):
        if not -0.375 <= shift_x <= 0.375:
            raise ValueError("Expected |shift_x| ≤ 0.375 m")
        if not np.isfinite(mu) or mu < 0:
            raise ValueError("Expected finite nonnegative dynamic viscosity")
        self._center = 0.75 + shift_x
        self._mu = mu
        x, t, h = _mesh(divisions, grading, self._center, obstacle)
        j, i = np.indices((len(t) - 1, len(x) - 1)).reshape(2, -1)
        self.velocity_xy, v = _mapped_nodes(x, t, h, i, j, 2)
        self.pressure_xy, p = _mapped_nodes(x, t, h, i, j, 1)
        self._cells = v
        self._operators(v, p, x, t, h, i, j)
        self._boundary(v, p, x, t, h, i, j)

    def _operators(self, v, p, x, t, h, i, j):
        w, q, basis, dx, dt = _basis()
        a, b = np.diff(x)[i, None], np.diff(t)[j, None]
        dh = np.diff(h)[i, None]
        # Values of local coordinates at quadrature points from Q1 weights.
        xi, eta = q[:, 1] + q[:, 3], q[:, 2] + q[:, 3]
        height = h[i, None] + dh * xi
        level = t[j, None] + b * eta
        # Cofactors of the Jacobian multiply the two basis derivatives.
        # Pressure and advection use these directly. Strain divides once
        # more by det(J) as it contains two physical derivatives.
        xx, xt = b * height, -dh * level
        self._quadrature = w, basis, dx, dt, xx, xt, a
        jac = a * xx
        gx = xx[:, :, None] * dx + xt[:, :, None] * dt
        gy = a[:, :, None] * dt

        self.mass = _assemble(v, v, basis.T @ ((w * jac)[:, :, None] * basis))
        self.divergence = hstack(
            [
                _assemble(p, v, (q.T * w) @ gx),
                _assemble(p, v, (q.T * w) @ gy),
            ],
            format="csr",
        )
        weight = (self._mu * w / jac)[:, :, None]

        def strain(test, trial):
            return _assemble(v, v, test.transpose(0, 2, 1) @ (weight * trial))

        kxx, kyy, kxy = strain(gx, gx), strain(gy, gy), strain(gy, gx)
        self.stiffness = bmat(
            [[2 * kxx + kyy, kxy], [kxy.T, kxx + 2 * kyy]], format="csr"
        )

    def _boundary(self, v, p, x, t, h, i, j):
        m = len(self.velocity_xy)
        top = j == len(t) - 2
        angled = top & (np.diff(h)[i] != 0)
        self.solid = np.unique(v[angled, 6:])
        self.inlet = np.unique(v[i == 0, ::3])
        fixed_y = np.unique(np.r_[v[j == 0, :3], v[top, 6:]])
        self.constrained = np.r_[self.inlet, self.solid, m + fixed_y]
        self._inlet_edges = v[i == 0, ::3] + m
        self._inlet_height = 0.5 * np.diff(t)[:, None]
        self._outlet = _integral(
            v[i == len(x) - 2, 2::3],
            self._inlet_height * np.array([1.0, 4.0, 1.0]) / 6,
            m,
        )
        k = i[angled]
        self._faces = (
            v[angled],
            p[angled, 2:],
            x[k],
            x[k + 1],
            h[k],
            h[k + 1],
            t[-1] - t[-2],
        )
        self._loads = {}

    def convection(self, velocity):
        """Integrate the advective form against each Q2 velocity basis."""
        m = len(self.velocity_xy)
        w, basis, dx, dt, xx, xt, a = self._quadrature
        u = velocity[:m][self._cells]
        v = velocity[m:][self._cells]
        uq = u @ basis.T
        tx = w * xx * uq
        tt = w * (xt * uq + a * (v @ basis.T))

        def component(values):
            delta = values - values[:, 4:5]
            term = tx * (delta @ dx.T) + tt * (delta @ dt.T)
            return _integral(self._cells, term @ basis, m)

        return np.concatenate((component(u), component(v)))

    def reservoir_convection(self, velocity):
        """Replace the tangential momentum entering the duct by zero."""
        normal = velocity[self.inlet]
        if not np.all(normal == normal[0]):
            raise ValueError("The inlet requires uniform X velocity")
        load = self.convection(velocity)
        edge = self._inlet_edges
        mass = np.array([[4.0, 2.0, -1.0], [2.0, 16.0, 2.0], [-1.0, 2.0, 4.0]]) / 30
        np.add.at(load, edge, normal[0] * self._inlet_height * (velocity[edge] @ mass))
        return load

    def outlet_flux(self, velocity):
        return float(self._outlet @ velocity[: len(self._outlet)])

    def _wall_integrals(self, bins):
        v, p, lo, hi, h0, h1, b = self._faces
        edges = np.linspace(
            self._center - _RADIUS, self._center + _RADIUS, 2 * bins + 1
        )
        edges[bins] = self._center
        # Clip every top edge at bin boundaries, even on strongly graded meshes.
        row, col = np.nonzero((edges[:-1, None] < hi) & (edges[1:, None] > lo))
        a = (hi - lo)[col]
        lft = (np.maximum(edges[row], lo[col]) - lo[col]) / a
        rgt = (np.minimum(edges[row + 1], hi[col]) - lo[col]) / a
        slope = (h1[col] - h0[col]) / a
        length = (rgt - lft) * a
        mid = (lft + rgt) / 2
        # Solid outward normal times ds is (slope, -1) dx.
        pressure = (-slope * length)[:, None] * np.column_stack((1 - mid, mid))
        # At the top, d_x = d_xi/a - slope*d_y. The physical d_y
        # uses the varying depth b*h(x) of the adjacent wet element.
        points, weights = np.polynomial.legendre.leggauss(8)
        xi = mid[:, None] + (rgt - lft)[:, None] * points / 2
        height = h0[col, None] + (h1 - h0)[col, None] * xi
        q2 = np.stack(
            ((1 - xi) * (1 - 2 * xi), 4 * xi * (1 - xi), xi * (2 * xi - 1)), axis=2
        )
        integral = (weights / height)[:, None, :] @ q2
        gy = (
            (length / (2 * b))[:, None, None]
            * np.array([1.0, -4.0, 3.0])[None, :, None]
            * integral
        ).reshape(len(col), 9)
        gx = -slope[:, None] * gy
        gx[:, 6:] += (rgt - lft)[:, None] * np.column_stack(
            (4 * mid - 3, 4 - 8 * mid, 4 * mid - 1)
        )
        # X component of mu (grad u + grad u^T) n, including normal stress.
        u = self._mu * (2 * slope[:, None] * gx - gy)
        w = -self._mu * gx

        def matrix(indices, values, size):
            rows = np.broadcast_to(row[:, None], values.shape)
            return csr_matrix(
                (values.ravel(), (rows.ravel(), indices.ravel())), (2 * bins, size)
            )

        m = len(self.velocity_xy)
        return (
            matrix(p[col], pressure, len(self.pressure_xy)),
            matrix(np.c_[v[col], m + v[col]], np.c_[u, w], 2 * m),
        )

    def wall_bins(self, velocity, pressure, bins=4):
        """X forces in N, indexed by left/right, increasing X, pressure/viscous.

        Each bin has equal length along its sloping side. Individual bins
        retain the supplied pressure datum, which cancels in the total.
        """
        if type(bins) is not int or bins <= 0:
            raise ValueError("Expected a positive integer bin count")
        if bins not in self._loads:
            self._loads[bins] = self._wall_integrals(bins)
        p, v = self._loads[bins]
        return np.column_stack((p @ pressure, v @ velocity)).reshape(2, bins, 2)

    def surface(self, velocity, pressure):
        """Whole lower-half pressure and symmetric viscous X forces in N."""
        p, v = self.wall_bins(velocity, pressure).sum(axis=(0, 1))
        return float(p), float(v)
