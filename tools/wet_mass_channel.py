"""Compare pressure projections on a 2D periodic channel of unit depth.

    OPENBLAS_NUM_THREADS=1 python3 -B tools/wet_mass_channel.py > channel.csv

All lengths are in metres. At n voxels/m, the two walls of the unit box
are inset by (1-w)/n, so the wet height changes slightly with density.
Pressure is sampled at nominal cell centres except in the wall method.
For a normal velocity v with mass M, let B=M/(rho*h) and A=h. The four
methods use these (flux, pressure force) pairs on the active Y links

    mac       (A v, -B dp)    half of each adjacent wet cell
    aperture  (A v, -A dp)    same masses
    mass_flux (B v, -B dp)    whole end cell on the nearest active link
    wall      (A v, -A dp)    same redistribution, end pressures at walls

Each starts with the same integrated no-slip flow. Add the exact face
average of grad(p)/rho to the stored acceleration, then project once.
Stored and physical (flux/aperture) velocity errors both use the exact
aperture speed as reference. The momentum diagnostic separately compares
stored Y velocity with the exact average over its wet mass. Velocity RMS
weights components by their masses. Pressure errors use wet volumes and
remove the mean error. The hydrostatic check distinguishes the response
to an imposed exact head from the rest state after solving for pressure.
No viscous, transport or time convergence claim follows from this test.
"""

import csv
from dataclasses import dataclass
import sys

import numpy as np


METHODS = ("mac", "aperture", "mass_flux", "wall")
DENSITIES = (16, 32, 64, 128)
FRACTIONS = (0.125, 0.25, 0.5, 0.75, 0.875, 1.0)
RHO = 2.0
DT = 0.01
G = 0.55


@dataclass(frozen=True)
class Channel:
    h: float
    edges: np.ndarray
    height: np.ndarray
    sample: np.ndarray
    dual_edges: np.ndarray
    mass_x: np.ndarray
    mass_y: np.ndarray
    flux_area: np.ndarray
    force_area: np.ndarray

    @property
    def centroid(self):
        return (self.edges[:-1] + self.edges[1:]) / 2


def channel(n, w, method):
    if method not in METHODS or n < 4 or not 0 < w <= 1:
        raise ValueError("Expected a known method, n >= 4 and 0 < w <= 1")
    h = 1 / n
    edges = h * np.arange(n + 1)[:, None]
    edges[0], edges[-1] = (1 - w) * h, 1 - (1 - w) * h
    sample = h * (np.arange(n)[:, None] + 0.5)
    if method == "wall":
        sample[[0, -1]] = edges[[0, -1]]
    height = np.diff(edges, axis=0)
    dual_edges = (edges[:-1] + edges[1:]) / 2
    if method in ("mass_flux", "wall"):
        dual_edges[[0, -1]] = edges[[0, -1]]
    span = np.diff(dual_edges, axis=0)
    opening = np.full_like(span, h)
    return Channel(
        h,
        edges,
        height,
        sample,
        dual_edges,
        RHO * h * height,
        RHO * h * span,
        span if method == "mass_flux" else opening,
        span if method in ("mac", "mass_flux") else opening,
    )


def divergence_flux(grid, vx, vy):
    """Net outward volume flux with X faces at left and sealed Y ends."""
    net = grid.height * (np.roll(vx, -1, axis=1) - vx)
    net[:-1] += grid.flux_area * vy
    net[1:] -= grid.flux_area * vy
    return net


def pressure(grid, rhs):
    """Solve the positive pressure graph by real FFT in X and elimination in Y."""
    n = rhs.shape[1]
    modes = np.fft.rfft(rhs, axis=1)
    eigen = 4 * np.sin(np.pi * np.arange(modes.shape[1]) / n) ** 2
    diagonal = (grid.height**2 / grid.mass_x) * eigen
    link = grid.flux_area * grid.force_area / grid.mass_y
    diagonal[:-1] += link
    diagonal[1:] += link
    # Pin the first sample of the X mean, whose equation is redundant.
    diagonal[0, 0] = 1
    modes[0, 0] = 0
    for j in range(1, n):
        factor = link[j - 1] / diagonal[j - 1]
        if j == 1:
            factor[0] = 0
        diagonal[j] -= factor * link[j - 1]
        modes[j] += factor * modes[j - 1]
    modes[-1] /= diagonal[-1]
    for j in range(n - 2, -1, -1):
        modes[j] = (modes[j] + link[j] * modes[j + 1]) / diagonal[j]
    modes[0, 0] = 0
    p = np.fft.irfft(modes, n=n, axis=1)
    return remove_mean(grid, p)


def remove_mean(grid, p):
    return p - np.average(p.mean(axis=1), weights=grid.height[:, 0])


def forces(grid, p):
    return (
        -grid.height * (p - np.roll(p, 1, axis=1)),
        -grid.force_area * np.diff(p, axis=0),
    )


def project(grid, vx, vy):
    p = pressure(grid, -divergence_flux(grid, vx, vy) / DT)
    fx, fy = forces(grid, p)
    return vx + DT * fx / grid.mass_x, vy + DT * fy / grid.mass_y, p


def flow(grid):
    """Integrate curl(psi) along each aperture and over each Y dual volume."""
    n = len(grid.height)
    x = np.arange(n + 1) * grid.h
    width = grid.edges[-1, 0] - grid.edges[0, 0]
    z = (grid.edges - grid.edges[0]) / width
    psi = width / np.pi * np.sin(np.pi * z) ** 2 * np.sin(2 * np.pi * x)
    psi[[0, -1]] = 0
    psi[:, -1] = psi[:, 0]
    ux = np.diff(psi[:, :-1], axis=0) / grid.height
    uy = -np.diff(psi[1:-1], axis=1) / grid.h
    t = (grid.dual_edges - grid.edges[0]) / width
    mean_sin2 = (1 - np.cos(np.pi * (t[1:] + t[:-1])) * np.sinc(np.diff(t, axis=0))) / 2
    mean_y = (
        -2
        * width
        * np.sinc(grid.h)
        * np.cos(2 * np.pi * (x[:-1] + grid.h / 2))
        * mean_sin2
    )
    return ux, uy, mean_y


def load(grid):
    """Pressure and independently integrated analytic gradient on open faces.

    The harmonic overlaps the streamfunction in X so work errors need not
    cancel. Its quadratic Y profile has nonzero gradient at both walls.
    """
    k = 2 * np.pi
    x = grid.h * np.arange(len(grid.height))
    phase = k * x + 0.43
    cos_p = 0.4 * np.cos(phase + k * grid.h / 2)

    def profile(y):
        return 1 + 0.9 * y + 0.75 * y**2

    def exact(y):
        return RHO * G * (y - 0.5) + cos_p * profile(y - 0.5)

    average = profile(grid.centroid - 0.5) + 0.75 * grid.height**2 / 12
    gx = -0.4 * k * np.sin(phase) * average
    gy = RHO * G + cos_p * np.sinc(grid.h) * (0.9 + 1.5 * (grid.edges[1:-1] - 0.5))
    return exact(grid.sample), exact(grid.centroid), gx / RHO, gy / RHO


def peak(field):
    return np.max(np.abs(field))


def rms(*pairs):
    square = sum(np.sum(weight * error**2) for weight, error in pairs)
    total = sum(error.shape[1] * np.sum(weight) for weight, error in pairs)
    return np.sqrt(square / total)


def hydrostatic(grid, shape):
    body = np.full((shape[0] - 1, shape[1]), G * DT)
    head = RHO * G * (grid.sample - 0.5)
    imposed = body + DT * forces(grid, head)[1] / grid.mass_y
    vx, vy, p = project(grid, np.zeros(shape), body)
    return dict(
        body_physical_max_m_s=peak(body * (grid.flux_area / grid.h - 1)),
        imposed_head_max_m_s=peak(imposed),
        rest_max_m_s=max(peak(vx), peak(vy)),
        rest_sample_max_pa=peak(remove_mean(grid, p - head)),
        rest_centroid_max_pa=peak(
            remove_mean(grid, p - RHO * G * (grid.centroid - 0.5))
        ),
    )


def measure(n, w, method):
    grid = channel(n, w, method)
    ux, uy, mean_y = flow(grid)
    sample, centroid, ax, ay = load(grid)
    vx0 = ux + DT * ax
    vy0 = uy * grid.h / grid.flux_area + DT * ay
    vx, vy, p = project(grid, vx0, vy0)
    physical = vy * grid.flux_area / grid.h
    sample_error = remove_mean(grid, p - sample)
    centroid_error = remove_mean(grid, p - centroid)
    wet_mass = RHO * (grid.edges[-1, 0] - grid.edges[0, 0])
    fx, fy = forces(grid, p)
    impulse = DT * np.sum(fy)
    body = DT * G * n * np.sum(grid.mass_y)
    power = np.sum(fx * vx) + np.sum(fy * vy)
    defect = (grid.flux_area - grid.force_area) * np.diff(p, axis=0) * vy
    row = dict(
        n=n,
        w=w,
        method=method,
        stored_max_m_s=max(peak(vx - ux), peak(vy - uy)),
        stored_rms_m_s=rms((grid.mass_x, vx - ux), (grid.mass_y, vy - uy)),
        stored_y_max_m_s=peak(vy - uy),
        physical_max_m_s=max(peak(vx - ux), peak(physical - uy)),
        physical_rms_m_s=rms((grid.mass_x, vx - ux), (grid.mass_y, physical - uy)),
        physical_y_max_m_s=peak(physical - uy),
        momentum_y_max_m_s=peak(vy - mean_y),
        momentum_y_rms_m_s=rms((grid.mass_y, vy - mean_y)),
        sample_max_pa=peak(sample_error),
        sample_rms_pa=rms((grid.height, sample_error)),
        centroid_max_pa=peak(centroid_error),
        centroid_rms_pa=rms((grid.height, centroid_error)),
        divergence_max_s_inv=peak(
            divergence_flux(grid, vx, vy) / (grid.h * grid.height)
        ),
        mass_x_error_kg=n * np.sum(grid.mass_x) - wet_mass,
        mass_y_error_kg=n * np.sum(grid.mass_y) - wet_mass,
        body_y_ns=body,
        pressure_y_ns=impulse,
        pressure_y_error_ns=impulse + DT * G * wet_mass,
        impulse_residual_y_ns=np.sum(grid.mass_y * (vy - vy0)) - impulse,
        pressure_work_j=DT * power,
        abs_work_defect_j=DT * np.sum(np.abs(defect)),
        **hydrostatic(grid, ux.shape),
    )
    if not all(np.isfinite(value) for key, value in row.items() if key != "method"):
        raise ValueError("Non-finite channel result")
    return row


def main():
    writer = None
    for n in DENSITIES:
        for w in FRACTIONS:
            for method in METHODS:
                row = measure(n, w, method)
                if writer is None:
                    writer = csv.DictWriter(sys.stdout, list(row), lineterminator="\n")
                    writer.writeheader()
                writer.writerow(row)


if __name__ == "__main__":
    main()
