"""Independent sparse pressure projection for the sealed cut bracket.

    OPENBLAS_NUM_THREADS=1 python3 -B tools/wet_projection_oracle.py 32 0.25

NumPy and SciPy are required. The cube is one metre across. The shift is
in cells along X. Pressure samples are nominal cell centres, including
in partially wet cells. The predictor uses the exact gradient averaged
over each open aperture, added to stored velocity. By linearity a target
with zero net cell flux cancels from the velocity error and pressure solve.
The default checks that increment. Use --ramp to construct the full
target by edge circulation and apply it as an acceleration from rest.

Let D map wet cell pressures to right-minus-left jumps. The normalized
aperture flux is F v, pressure force is -h² Sᵀ D p, and velocity mass is
rho h³ m. MAC uses different flux and force maps. The other methods use
S=F. Solve the integrated pressure equations, removing the constant mode.
Force on the part is the outer pressure force less the free-link force.
The diagonal rules put the force moment weights directly on the
aperture diagonal. The startup comparison adds a ceil(sqrt(n)) stencil.
Balanced6 instead projects a six-link diagonal correction with four
prescribed moments onto constant and linear functions of wall distance.
"""

import argparse
import csv
from dataclasses import dataclass
import sys

import numpy as np
from scipy import sparse
from scipy.sparse.linalg import LinearOperator, cg

from bracket_flux_moments import construct
from bracket_mass_loops import DENSITIES, SHIFTS, bracket
from wall_flux_moments import force_weights
from wet_projection_curl import velocities


METHODS = (
    "mac",
    "adjoint",
    "prism",
    "spread6",
    "force6",
    "diagonal6",
    "distributed",
    "balanced6",
)
RAMP_METHODS = ("mac", "diagonal6", "sqrt", "distributed", "balanced6")
RHO = 2.0
DT = 0.01
G = np.array([1.1, -0.43, 0.61])
H = np.array([[0.7, 0.51, -0.28], [0.51, -0.5, 0.36], [-0.28, 0.36, 0.9]])


@dataclass(frozen=True)
class Axis:
    cells: np.ndarray
    opening: np.ndarray
    gradient: np.ndarray
    cuts: tuple

    @property
    def active(self):
        return self.opening > 0


def boxes(n, shift, axis):
    """Disjoint transverse footprints with axial intervals in 0.01 cells."""
    a, b, c = (n * i + int(100 * shift) for i in (21, 42, 79))
    u, v, w = (n * i for i in (21, 42, 79))
    z = (28 * n, 72 * n)
    if axis == 0:
        return (((a, c), (u, v), z), ((a, b), (v, w), z))
    return (((a, b), (u, w), z), ((b, c), (u, v), z))


def direction(n, shift, axis, indices):
    """One row per ray column. Integrate the linear gradient on the opening."""
    cells = np.moveaxis(indices, axis, -1).reshape(-1, n)
    area = np.moveaxis(bracket(n, shift, axis), axis, -1).reshape(-1, n - 1)
    transverse = [d for d in range(3) if d != axis]
    starts = 100 * np.indices((n, n)).reshape(2, -1)
    planes = 100 * np.arange(1, n)
    scale = 100 * n
    centre = H[axis, transverse] @ (starts + 50) / scale
    gradient = G[axis] + centre[:, None] + H[axis, axis] * planes / scale
    cuts = []
    for box in boxes(n, shift, axis):
        lo, hi = box[axis]
        bounds = np.array([box[d] for d in transverse])
        left = np.maximum(starts, bounds[:, :1])
        right = np.minimum(starts + 100, bounds[:, 1:])
        blocked = np.maximum(right - left, 0).prod(axis=0)
        cuts.append((lo, hi, blocked))
        # Subtract each covered rectangle's moment about the square centre.
        offset = H[axis, transverse] @ (left + right - 2 * starts - 100) / (2 * scale)
        inside = (lo <= planes) & (planes <= hi)
        opening = area[:, inside]
        gradient[:, inside] -= np.divide(
            (blocked * offset / 10000)[:, None],
            opening,
            out=np.zeros_like(opening),
            where=opening > 0,
        )
    return Axis(cells, area, gradient[area > 0], tuple(cuts))


def end_links(n, lo, hi, count):
    """Open planes ordered away from each wall, including coincident cuts."""
    planes = 100 * np.arange(1, n)
    for wall, sign in ((lo, -1), (hi, 1)):
        distance = sign * (planes - wall)
        links = np.flatnonzero(distance > 0)[::sign][:count]
        if len(links) != count:
            raise ValueError("Wall correction reaches the exterior")
        yield links, distance[links[0]] / 100


def balanced_correction(w):
    """Minimum-norm mass correction followed by the linear projection."""
    x = w + np.arange(6)
    basis = np.vander(x, 4, increasing=True)
    target = [w - 0.5, w * (w - 1) / 2, 0, 0]
    b = np.linalg.lstsq(basis.T, target, rcond=None)[0]
    q, _ = np.linalg.qr(basis[:, :2])
    return (q @ q.T) * b


def moment_map(direction, rule):
    """Assemble F in the same column-major face order as the incidence rows."""
    areas = np.column_stack([cut[2] for cut in direction.cuts])
    groups, labels = np.unique(areas, axis=0, return_inverse=True)
    labels = labels.ravel()
    blocks = []
    n = direction.cells.shape[1]
    for index, fractions in enumerate(groups):
        rays = [
            (lo, hi, a / 10000)
            for (lo, hi, _), a in zip(direction.cuts, fractions, strict=True)
            if a
        ]
        if rule == "balanced":
            area = direction.opening[labels == index][0]
            flux = np.diag(area)
            for lo, hi, fraction in rays:
                for links, w in end_links(n, lo, hi, 6):
                    flux[np.ix_(links, links)] += fraction * balanced_correction(w)
        else:
            area, _, flux = construct(n, rays, 6, rule)
        if np.max(np.abs(direction.opening[labels == index] - area)) > 1e-13:
            raise ValueError("Column and face intersections disagree")
        active = area > 0
        blocks.append(sparse.csr_matrix(flux[np.ix_(active, active)]))
    return sparse.block_diag([blocks[i] for i in labels], format="csr")


def diagonal_mass(direction, count):
    """Apply the two wall moments independently on each cut subarea."""
    mass = direction.opening.copy()
    for lo, hi, blocked in direction.cuts:
        for links, w in end_links(direction.cells.shape[1], lo, hi, count):
            mass[:, links] += (blocked / 10000)[:, None] * force_weights(w, count)
    if np.any(mass[~direction.active]):
        raise ValueError("Diagonal wall correction touches a closed face")
    return mass[direction.active]


def maps(axes, wet, method):
    """Return F, S and dimensionless masses on active links."""
    if method in ("diagonal6", "distributed", "sqrt"):
        n = axes[0].cells.shape[1]
        counts = {"diagonal6": 6, "distributed": 3 * n // 16, "sqrt": int(np.ceil(np.sqrt(n)))}
        count = counts[method]
        mass = np.concatenate([diagonal_mass(d, count) for d in axes])
        flux = sparse.diags(mass, format="csr")
        return flux, flux, mass
    if method in ("spread6", "force6", "balanced6"):
        flux = sparse.block_diag(
            [moment_map(d, method[:-1]) for d in axes], format="csr"
        )
        return flux, flux, np.asarray(flux.sum(axis=0)).ravel()
    areas = np.concatenate([d.opening[d.active] for d in axes])
    flux = sparse.diags(areas, format="csr")
    if method == "prism":
        return flux, flux, areas
    if method not in ("mac", "adjoint"):
        raise ValueError("Unknown projection method")
    mass = np.concatenate(
        [
            (wet[d.cells[:, :-1][d.active]] + wet[d.cells[:, 1:][d.active]]) / 2
            for d in axes
        ]
    )
    force = sparse.diags(mass, format="csr") if method == "mac" else flux
    return flux, force, mass


def incidence(axes, count):
    left = np.concatenate([d.cells[:, :-1][d.active] for d in axes])
    right = np.concatenate([d.cells[:, 1:][d.active] for d in axes])
    if np.any(left < 0) or np.any(right < 0):
        raise ValueError("Open face touching a dry cell")
    return sparse.csr_matrix(
        (
            np.tile([-1.0, 1.0], len(left)),
            np.column_stack((left, right)).ravel(),
            2 * np.arange(len(left) + 1),
        ),
        shape=(len(left), count),
    )


def solve(matrix, rhs):
    """Give the constant mode eigenvalue one, then use diagonal scaling."""
    operator = LinearOperator(matrix.shape, matvec=lambda p: matrix @ p + p.mean())
    scaling = sparse.diags(1 / matrix.diagonal())
    p, status = cg(operator, rhs - rhs.mean(), M=scaling, rtol=1e-13, atol=0)
    if status != 0 or not np.all(np.isfinite(p)):
        raise ValueError(f"Pressure solve failed with status {status}")
    return p


def rows(n, shift, *, ramp=False):
    if n not in DENSITIES or n < 32 or shift not in SHIFTS:
        raise ValueError("Use a study density from 32/m and a known shift")
    h = 1 / n
    volume = bracket(n, shift)
    wet = volume[volume > 0]
    indices = np.full(volume.shape, -1)
    indices[volume > 0] = np.arange(len(wet))
    xyz = (np.argwhere(volume > 0) + 0.5) * h
    axes = [direction(n, shift, d, indices) for d in range(3)]
    jumps = incidence(axes, len(wet))
    areas = np.concatenate([d.opening[d.active] for d in axes])
    counts = [len(d.gradient) for d in axes]
    linear = xyz @ G
    cases = (
        ("hydro", linear, np.repeat(G, counts)),
        (
            "flow",
            linear + 0.5 * np.sum((xyz @ H) * xyz, axis=1),
            np.concatenate([d.gradient for d in axes]),
        ),
    )
    if ramp:
        velocity = velocities(n, shift, axes)
        _, pressure, gradient = cases[1]
        cases = (("ramp", pressure, gradient + (RHO / DT) * velocity),)
    for method in (RAMP_METHODS if ramp else METHODS):
        flux, force, mass = maps(axes, wet, method)
        if np.any(mass <= 0):
            raise ValueError("Nonpositive active velocity mass")
        net = (jumps.T @ flux).tocsr()
        pressure_gradient = (force.T @ jumps).tocsr()
        matrix = (net @ sparse.diags(1 / mass) @ pressure_gradient).tocsr()
        for case, target, gradient in cases:
            predicted = DT / RHO * gradient
            p = solve(matrix, (RHO * h / DT) * (net @ predicted))
            error = p - target
            error -= np.average(error, weights=wet)
            applied = -(h**2) * (pressure_gradient @ p)
            stored = predicted + DT * applied / (RHO * h**3 * mass)
            physical = (flux @ stored) / areas
            if ramp:
                physical -= velocity
            divergence = np.max(np.abs(net @ stored) / (h * wet))
            if not np.isfinite(divergence) or divergence > 1e-8:
                raise ValueError("Projected aperture flux is not divergence free")
            part = []
            for d, free in zip(
                axes, np.split(applied, np.cumsum(counts)[:-1]), strict=True
            ):
                outer = h**2 * np.sum(p[d.cells[:, 0]] - p[d.cells[:, -1]])
                part.append(outer - free.sum())
            yield dict(
                n=n,
                shift_cells=shift,
                case=case,
                method=method,
                pressure_rms_pa=np.sqrt(np.average(error**2, weights=wet)),
                speed_rms_m_s=np.sqrt(np.average(physical**2, weights=areas)),
                speed_max_m_s=np.max(np.abs(physical)),
                force_x_n=part[0],
                force_y_n=part[1],
                force_z_n=part[2],
            )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("n", type=int, choices=DENSITIES[1:])
    parser.add_argument("shift_cells", type=float, choices=SHIFTS)
    parser.add_argument("--ramp", action="store_true", help="Test acceleration from rest")
    args = parser.parse_args()
    results = list(rows(args.n, args.shift_cells, ramp=args.ramp))
    writer = csv.DictWriter(sys.stdout, list(results[0]), lineterminator="\n")
    writer.writeheader()
    writer.writerows(results)


if __name__ == "__main__":
    main()
