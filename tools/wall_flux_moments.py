"""Paired moment corrections on the wet-mass channel at Cartesian pressures.

    OPENBLAS_NUM_THREADS=1 python3 -B tools/wall_flux_moments.py > moments.csv

Uses wet_mass_channel for geometry and analytic data. All methods, including
the four controls, use the dense normal operator below. Normal speeds v are
stored variables. The aperture velocity is T v, flux is h T v per metre of
depth, and pressure force is -h Tᵀ Δp except for the unpaired MAC control.
The exact no-slip flow initializes T v. The analytic acceleration is added
to v, so the body-only test exposes any physical acceleration mismatch.

Pressure condition numbers refer to the integrated operator with the global
constant removed. Boundaries are flat, stencils are disjoint, and the tangential
direction is periodic. No transport, viscous or time convergence claim follows.
"""

import csv
from dataclasses import dataclass
from operator import index
import sys

import numpy as np

import wet_mass_channel as channel
from wet_mass_channel import DT, G, RHO, peak, remove_mean, rms


MOMENTS = {
    f"{rule}{count}": (count, rule)
    for count in (4, 6)
    for rule in ("edge", "pair", "spread", "sym", "force")
}
METHODS = channel.METHODS + tuple(MOMENTS)


def weights(w, count):
    """Minimum-norm extrapolation to the wall, exact through degree two."""
    count = index(count)
    if not 0 < w <= 1 or count < 3:
        raise ValueError("Expected a wet width in (0,1] and at least three links")
    x = w + np.arange(count, dtype=float)
    moments = np.vstack((np.ones(count), x, x * x))
    return np.linalg.lstsq(moments, [1.0, 0.0, 0.0], rcond=None)[0]


def force_weights(w, count):
    """Minimum-norm correction for linear and quadratic pressure reactions."""
    count = index(count)
    if not 0 < w <= 1 or count < 2:
        raise ValueError("Expected a wet width in (0,1] and at least two links")
    moments = np.vstack((np.ones(count), np.arange(count)))
    return np.linalg.lstsq(moments, [w - 0.5, -0.5 * w * w], rcond=None)[0]


def end_block(w, count, rule):
    """One wall in order of increasing distance. Return T and M/(rho A h)."""
    c = weights(w, count)
    if rule == "force":
        # Even when w=1/2 the required first moment is nonzero.
        g = force_weights(w, count)
    elif rule == "sym":
        g = (w - 0.5) * c
    else:
        lengths = {"edge": 1, "pair": 2, "spread": count}
        if rule not in lengths:
            raise ValueError("Unknown redistribution")
        k = lengths[rule]
        g = np.zeros(count)
        g[:k] = (w - 0.5) / k
    mass = 1 + (w - 0.5) * c
    if np.any(mass <= 0):
        raise ValueError("Non-positive normal mass")
    transform = np.eye(count) + np.outer(g, c)
    return transform, mass


@dataclass(frozen=True)
class Column:
    grid: channel.Channel
    transform: np.ndarray
    force_map: np.ndarray
    mass_y: np.ndarray

    def divergence(self, vx, vy):
        """Outward net volume flux."""
        net = self.grid.height * (np.roll(vx, -1, axis=1) - vx)
        y = self.grid.h * (self.transform @ vy)
        net[:-1] += y
        net[1:] -= y
        return net

    def forces(self, pressure):
        return (
            -self.grid.height * (pressure - np.roll(pressure, 1, axis=1)),
            -self.grid.h * (self.force_map.T @ np.diff(pressure, axis=0)),
        )

    def pressure_block(self, mode):
        """Integrated graph after Fourier reduction in periodic X."""
        n = len(self.grid.height)
        incidence = np.diff(np.eye(n), axis=0)
        normal = self.grid.h**2 * self.transform @ (self.force_map.T / self.mass_y)
        x = 4 * np.sin(np.pi * mode / n) ** 2 * self.grid.height**2 / self.grid.mass_x
        return incidence.T @ normal @ incidence + np.diag(x[:, 0])

    def pressure_condition(self):
        # Eigenvalues increase with sin²(pi k/n) by the min-max principle.
        # The smallest positive eigenvalue is either the second eigenvalue
        # at zero or the first at mode 1. The largest is at Nyquist.
        bottom = min(
            np.linalg.eigvalsh(self.pressure_block(0))[1],
            np.linalg.eigvalsh(self.pressure_block(1))[0],
        )
        if bottom <= 0:
            raise ValueError("Singular pressure graph after removing the constant")
        return (
            np.linalg.eigvalsh(self.pressure_block(len(self.grid.height) // 2))[-1]
            / bottom
        )

    def project(self, vx, vy):
        """Solve all X modes. A single input column denotes a uniform X mode."""
        n, size = vx.shape
        if (
            n != len(self.grid.height)
            or size not in (1, n)
            or vy.shape != (n - 1, size)
        ):
            raise ValueError("Expected matching wet channel velocity components")
        modes = np.fft.rfft(-self.divergence(vx, vy) / DT, axis=1)
        graph = self.pressure_block(0)
        diagonal = np.diag((self.grid.height**2 / self.grid.mass_x)[:, 0])
        modes[:, 0] = np.linalg.solve(graph + 1 / (n * RHO), modes[:, 0])
        for k in range(1, modes.shape[1]):
            matrix = graph + 4 * np.sin(np.pi * k / n) ** 2 * diagonal
            modes[:, k] = np.linalg.solve(matrix, modes[:, k])
        p = remove_mean(self.grid, np.fft.irfft(modes, n=size, axis=1))
        fx, fy = self.forces(p)
        return vx + DT * fx / self.grid.mass_x, vy + DT * fy / self.mass_y, p


def column(n, w, method):
    if method in channel.METHODS:
        grid = channel.channel(n, w, method)
        return Column(
            grid,
            np.diag(grid.flux_area[:, 0] / grid.h),
            np.diag(grid.force_area[:, 0] / grid.h),
            grid.mass_y,
        )
    if method not in MOMENTS:
        raise ValueError("Unknown wall method")
    count, rule = MOMENTS[method]
    if n - 1 < 2 * count:
        raise ValueError("Wall stencils would overlap")
    grid = channel.channel(n, w, "mac")
    block, relative = end_block(w, count, rule)
    transform = np.eye(n - 1)
    mass = np.ones((n - 1, 1))
    for end in (slice(count), slice(-1, -count - 1, -1)):
        transform[end, end] = block
        mass[end, 0] = relative
    return Column(grid, transform, transform, RHO * grid.h**2 * mass)


def hydrostatic(model):
    grid = model.grid
    body = np.full_like(model.mass_y, DT * G)
    head = RHO * G * (grid.sample - 0.5)
    imposed = body + DT * model.forces(head)[1] / model.mass_y
    vx, vy, p = model.project(np.zeros_like(head), body)
    error = model.transform @ body - body
    return dict(
        body_physical_max_m_s=peak(error),
        body_physical_max_m_s2=peak(error) / DT,
        body_physical_rms_m_s2=rms((model.mass_y, error)) / DT,
        imposed_head_max_m_s=peak(imposed),
        rest_max_m_s=max(peak(vx), peak(vy)),
        rest_sample_max_pa=peak(remove_mean(grid, p - head)),
        rest_centroid_max_pa=peak(
            remove_mean(grid, p - RHO * G * (grid.centroid - 0.5))
        ),
    )


def measure(n, w, method):
    model = column(n, w, method)
    grid, transform, mass = model.grid, model.transform, model.mass_y
    ux, uy, _ = channel.flow(grid)
    sample, centroid, ax, ay = channel.load(grid)
    stored = np.linalg.solve(transform, uy)
    initial_x, initial_y = ux + DT * ax, stored + DT * ay
    vx, vy, p = model.project(initial_x, initial_y)
    physical = transform @ vy
    sample_error = remove_mean(grid, p - sample)
    centroid_error = remove_mean(grid, p - centroid)
    wet_mass = RHO * (grid.edges[-1, 0] - grid.edges[0, 0])
    fx, fy = model.forces(p)
    impulse = DT * np.sum(fy)
    work = DT * (np.sum(fx * vx) + np.sum(fy * vy))
    defect = grid.h * ((transform - model.force_map) @ vy) * np.diff(p, axis=0)
    # Projection loss for a paired map equals the kinetic energy of
    # the update. This identity probes work at the stored velocities.
    energy_residual = 0.0
    for before, after, weight in ((initial_x, vx, grid.mass_x), (initial_y, vy, mass)):
        energy_residual += 0.5 * np.sum(
            weight * (after**2 - before**2 + (after - before) ** 2)
        )
    row = dict(
        n=n,
        w=w,
        method=method,
        mass_min_ratio=mass.min() / (RHO * grid.h**2),
        transform_cond=np.linalg.cond(transform),
        pressure_cond=model.pressure_condition(),
        initial_stored_y_max_m_s=peak(stored - uy),
        interpolation_max_m_s=peak(transform @ uy - uy),
        stored_max_m_s=max(peak(vx - ux), peak(vy - uy)),
        stored_rms_m_s=rms((grid.mass_x, vx - ux), (mass, vy - uy)),
        stored_y_max_m_s=peak(vy - uy),
        physical_max_m_s=max(peak(vx - ux), peak(physical - uy)),
        physical_rms_m_s=rms((grid.mass_x, vx - ux), (mass, physical - uy)),
        physical_y_max_m_s=peak(physical - uy),
        sample_max_pa=peak(sample_error),
        sample_rms_pa=rms((grid.height, sample_error)),
        centroid_max_pa=peak(centroid_error),
        centroid_rms_pa=rms((grid.height, centroid_error)),
        divergence_max_s_inv=peak(model.divergence(vx, vy) / (grid.h * grid.height)),
        mass_x_error_kg=n * np.sum(grid.mass_x) - wet_mass,
        mass_y_error_kg=n * np.sum(mass) - wet_mass,
        body_y_ns=DT * G * n * np.sum(mass),
        pressure_y_ns=impulse,
        pressure_y_error_ns=impulse + DT * G * wet_mass,
        impulse_residual_y_ns=np.sum(mass * (vy - initial_y)) - impulse,
        pressure_work_j=work,
        abs_work_defect_j=DT * np.sum(np.abs(defect)),
        projection_energy_residual_j=energy_residual,
        **hydrostatic(model),
    )
    if not all(np.isfinite(value) for key, value in row.items() if key != "method"):
        raise ValueError("Non-finite wall moment result")
    return row


def main():
    writer = None
    for n in channel.DENSITIES:
        for w in channel.FRACTIONS:
            for method in METHODS:
                row = measure(n, w, method)
                if writer is None:
                    writer = csv.DictWriter(sys.stdout, list(row), lineterminator="\n")
                    writer.writeheader()
                writer.writerow(row)


if __name__ == "__main__":
    main()
