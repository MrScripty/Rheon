"""Amplification of inviscid tangential shear translated around a periodic slab.

    python3 -B tools/periodic_shear_modes.py > shear.csv

A constant normal speed advects a velocity depending only on the normal
coordinate. Use the kinetic-energy norm, including the volume of each
cell. Gains multiply velocity norms. Their squares multiply energies.
The cycle method uses the three-cell rule. Smooth errors include all
phases of a unit-amplitude sinusoid at one wavelength per domain.
"""

import csv
import sys

import numpy as np


METHODS = ("centered", "affine", "skew", "cycle")


def line(n):
    """Two exterior coarse quarters and an interior fine half, in fine widths."""
    if n < 16 or n % 8:
        raise ValueError("Expected a multiple of eight, at least 16")
    return np.repeat([2., 1., 2.], [n//8, n//2, n//8])


def generator(n, method):
    """Return the flux divergence for translation to the right in mass coordinates."""
    if method not in METHODS:
        raise ValueError("Unknown interface advection")
    width = line(n)
    faces = np.eye(len(width))
    right = np.roll(faces, -1, axis=0)
    fraction = (width / (width + np.roll(width, -1)))[:, None] if method == "affine" else .5
    trace = faces + fraction * (right-faces)
    rate = (right-faces).T @ trace
    if method == "skew":
        # From coarse to fine, the two coarse and four fine sample centres
        # balance about the transition. Fit the normal gradient to their
        # cell averages then evaluate a quarter of a fine width forward.
        for outer, direction in ((n//8-1, 1), (5*n//8, -1)):
            ids = (outer + direction*np.array([0, -1, 1, 2, 3, 4])) % len(width)
            distance = np.array([-1., -3., .5, 1.5, 2.5, 3.5])
            weighted = distance * width[ids]
            shift = weighted @ faces[ids] / (4 * (weighted @ distance))
            incoming = direction*(faces[ids[2]]-faces[outer])
            term = np.outer(incoming, shift)
            rate += term - term.T
    if method == "cycle":
        # Circulate an exchange around each consecutive triple. Weight
        # zero on the fine grid leaves the centered bulk rule there.
        # Uniform coarse cells have weight 3/32, edge coarse cells 1/8.
        distance = (width + np.roll(width, -1))/2
        weight = (width**2 - 1)/(8*distance*np.roll(distance, 1))
        jump = right - faces
        term = (np.roll(jump, 1, axis=0)*weight[:, None]).T @ jump
        rate += term.T - term
    # A = M^(-1/2) rate M^(-1/2) evolves sqrt(M) times velocity.
    return rate / np.sqrt(np.outer(width, width))


def advance(a, courant):
    """Third-order SSP Runge-Kutta with constant normal mass flux."""
    z = courant * a
    return np.eye(len(a)) + z + z@z/2 + z@z@z/6


def smooth_errors(n, transit):
    """Exact minimum and maximum RMS errors over all initial sine phases."""
    width = line(n)/n
    phase = 2*np.pi*(np.cumsum(width) - width/2)
    averages = np.column_stack((np.sin(phase), np.cos(phase)))
    averages *= (np.sqrt(width)*np.sinc(width))[:, None]
    # After a full circuit the exact wave returns to its initial cell
    # averages. Unit vectors in this two-column basis span all phases.
    high, low = np.linalg.svd(transit @ averages - averages, compute_uv=False)
    return float(low), float(high)


def measure(n, method, courant):
    a = generator(n, method)
    step = advance(a, courant)
    passes = round(n / abs(courant))
    if abs(passes*abs(courant) - n) > 1e-12:
        raise ValueError("The time step must divide one transit")
    transit = np.linalg.matrix_power(step, passes)
    low, high = smooth_errors(n, transit)
    return dict(
        n=n, method=method, courant=courant, steps_per_transit=passes,
        symmetric_rate=float(np.linalg.norm(a+a.T, 2)/2),
        spectral_radius=float(np.max(np.abs(np.linalg.eigvals(step)))),
        step_gain=float(np.linalg.norm(step, 2)),
        transit_gain=float(np.linalg.norm(transit, 2)),
        ten_transit_gain=float(np.linalg.norm(np.linalg.matrix_power(transit, 10), 2)),
        minimum_wave_rms=low, maximum_wave_rms=high,
    )


def main():
    rows = [measure(n, method, c) for n in (16, 32, 64, 128)
            for method in METHODS for c in (.1, .4)]
    writer = csv.DictWriter(sys.stdout, list(rows[0]), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
