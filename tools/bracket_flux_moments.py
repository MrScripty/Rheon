"""Pressure and flux algebra on every axial column of the 3D cut bracket.

    OPENBLAS_NUM_THREADS=1 python3 -B tools/bracket_flux_moments.py > columns.csv

Measures use unit density and a one metre cube. One velocity per open
Cartesian link represents all subareas. Only the two terminal stencils
on each intercepted ray change. This checks the mass and pressure parts
before coupling the three components in a pressure solve.
"""

import csv
from functools import lru_cache
import sys

import numpy as np

from bracket_mass_loops import AXES, DENSITIES, SHIFTS
from pressure_split import geometry
from pressure_work import SOLID_M3
from wall_flux_moments import force_weights, weights


@lru_cache(maxsize=1)
def columns(n, shift, axis):
    """Partition each transverse square into clear, short and long rays.

    Each line through the L-shaped solid intersects at most one interval.
    Group identical pairs of blocked areas, retaining exact multiplicities.
    Coordinates and lengths are in hundredths of a cell.
    """
    if n not in DENSITIES or n < 32 or shift not in SHIFTS or axis not in (0, 1, 2):
        raise ValueError("Use a study grid of at least 32/m and a known shift and axis")
    offset = int(100 * shift)
    x = tuple(i * n + offset for i in (21, 42, 79))
    y = tuple(i * n for i in (21, 42, 79))
    z = (28 * n, 72 * n)

    def widths(a, b):
        left = 100 * np.arange(n)
        return np.maximum(0, np.minimum(b, left + 100) - np.maximum(a, left))

    if axis == 2:
        xx = widths(x[0], x[1])
        yy = widths(y[0], y[1])
        footprint = np.outer(xx, widths(y[0], y[2])) + np.outer(widths(x[1], x[2]), yy)
        intervals = [z]
        blocks = footprint.reshape(-1, 1)
    else:
        (a, b, c), (u, v, w) = (x, y) if axis == 0 else (y, x)
        intervals = [(a, c), (a, b)]
        depth = widths(*z)
        blocks = np.column_stack(
            [
                np.outer(segment, depth).ravel()
                for segment in (widths(u, v), widths(v, w))
            ]
        )
    types, counts = np.unique(blocks, axis=0, return_counts=True)
    result = []
    for areas, count in zip(types, counts, strict=True):
        rays = [
            (lo, hi, area / 10000.0)
            for (lo, hi), area in zip(intervals, areas, strict=True)
            if area
        ]
        result.append((int(count), tuple(rays)))
    return tuple(result)


def construct(n, rays, count, method):
    """Return aperture fractions, normalized masses and flux matrix.

    Q = h² F v, M = rho h³ diag(Fᵀ 1). Interior link i sits at (i+1)h.
    A coincident wall leaves the end cell on its fluid side completely wet.
    """
    faces = 100 * np.arange(1, n)
    area = np.ones(n - 1)
    flux = np.zeros((n - 1, n - 1))
    mass = np.zeros(n - 1)
    for lo, hi, fraction in rays:
        area[(lo <= faces) & (faces <= hi)] -= fraction
        # Step away from each wall, starting at the nearest clear plane.
        for anchor, sign in ((lo, -1), (hi, 1)):
            first = (anchor - 1) // 100 if sign < 0 else anchor // 100 + 1
            ids = first - 1 + sign * np.arange(count)
            if min(ids) < 0 or max(ids) >= n - 1:
                raise ValueError("Wall extrapolation reaches the exterior")
            wet = abs(100 * first - anchor) / 100
            c = weights(wet, count)
            # Assign the deficit to the velocity samples before choosing
            # the flux carrying it. All five rules have the same mass.
            mass[ids] += fraction * (wet - 0.5) * c
            if method == "force":
                g = force_weights(wet, count)
            elif method == "sym":
                g = (wet - 0.5) * c
            else:
                width = {"edge": 1, "pair": 2, "spread": count}[method]
                g = np.zeros_like(c)
                g[:width] = (wet - 0.5) / width
            flux[np.ix_(ids, ids)] += fraction * np.outer(g, c)
    area[np.abs(area) < 1e-13] = 0
    flux[np.diag_indices(n - 1)] += area
    mass += area
    if (
        np.any(area < 0)
        or np.any(mass[area == 0] != 0)
        or np.any(mass[area > 0] <= 0)
        or np.any(flux[area == 0])
        or np.any(flux[:, area == 0])
    ):
        raise ValueError("Invalid active faces or masses")
    return area, mass, flux


def measure(n, shift, axis, count, method):
    if count not in (4, 6) or method not in ("edge", "pair", "spread", "sym", "force"):
        raise ValueError("Unknown wall flux rule")
    h = 1 / n
    x = np.arange(1, n) * h
    # Arbitrary test velocities and pressure, with zero exterior velocity.
    speed = np.sin(7 * x) + 0.2 * np.cos(4 * x)
    pressure = np.sin(3 * (np.arange(n) + 0.5) * h)
    active_volume = free_volume = power_defect = quadratic_error = 0.0
    minimum = maximum = lower = upper = 1.0
    physical = hydro = 0.0
    types = 0
    for multiplicity, rays in columns(n, shift, axis):
        area, mass, flux = construct(n, rays, count, method)
        types += 1
        active = area > 0
        column_mass = mass.sum()
        expected = n - 1 - sum((hi - lo) * fraction / 100 for lo, hi, fraction in rays)
        if abs(column_mass - expected) > 5e-11:
            raise ValueError("Column mass mismatch")
        scale = h**3 * multiplicity
        active_volume += scale * column_mass
        free_volume += scale * area.sum()
        ratios = mass[active] / area[active]
        minimum = min(minimum, ratios.min())
        maximum = max(maximum, ratios.max())
        # The pressure quadratic form is F M^-1 Fᵀ acting on jumps.
        # Factor out the ordinary aperture weights to measure the change.
        changed = np.any(flux != np.diag(area), axis=1) | np.any(
            flux != np.diag(area), axis=0
        )
        if np.any(changed):
            compact = flux[np.ix_(changed, changed)]
            normalized = compact / np.sqrt(area[changed, None] * mass[None, changed])
            spectrum = np.linalg.eigvalsh(normalized @ normalized.T)
            lower = min(lower, spectrum[0])
            upper = max(upper, spectrum[-1])
        # Uniform acceleration of the stored velocities must cancel the
        # pressure impulse exactly. Aperture velocity can still differ.
        response = flux.T @ np.ones_like(x)
        hydro = max(hydro, np.max(np.abs(response[active] / mass[active] - 1)))
        physical = max(
            physical, np.max(np.abs(flux.sum(axis=1)[active] / area[active] - 1))
        )
        q = h * h * (flux @ speed)
        outward = np.diff(np.r_[0.0, q, 0.0])
        force = -h * h * (flux.T @ np.diff(pressure))
        power_defect += multiplicity * abs(speed @ force - pressure @ outward)
        # p = x_d²/2. Include prescribed end half volumes at their wall
        # positions. Compare the momentum reaction with -integral_solid x_d.
        moment = sum(
            fraction * ((hi * h / 100) ** 2 - (lo * h / 100) ** 2) / 2
            for lo, hi, fraction in rays
        )
        quadratic_error += (
            multiplicity * h * h * (h * (x @ flux.sum(axis=1)) + 0.5 * h - 0.5 + moment)
        )
    if (
        max(
            abs(active_volume + h + SOLID_M3 - 1),
            abs(free_volume - geometry(n, shift)[axis][1]),
        )
        > 5e-12
    ):
        raise ValueError("Volume closure failure")
    if lower <= 0:
        raise ValueError("Singular pressure response")
    return dict(
        n=n,
        shift_cells=shift,
        axis=AXES[axis],
        method=method + str(count),
        types=types,
        active_volume_m3=active_volume,
        aperture_volume_m3=free_volume,
        min_mass_ratio=minimum,
        max_mass_ratio=maximum,
        min_pressure_ratio=lower,
        max_pressure_ratio=upper,
        hydrostatic_max_m_s2=hydro,
        uniform_aperture_error_m_s2=physical,
        absolute_power_error_w=power_defect,
        quadratic_force_error_n=quadratic_error,
    )


def main():
    writer = None
    for n in DENSITIES[1:]:
        for shift in SHIFTS:
            for axis in range(3):
                for count in (4, 6):
                    for method in ("edge", "pair", "spread", "sym", "force"):
                        row = measure(n, shift, axis, count, method)
                        if writer is None:
                            writer = csv.DictWriter(
                                sys.stdout, list(row), lineterminator="\n"
                            )
                            writer.writeheader()
                        writer.writerow(row)


if __name__ == "__main__":
    main()
