"""Pressure projection of a 1 m/s inlet impulse past fixed voxel obstacles."""

import argparse
import json
from time import perf_counter

import numpy as np
from scipy.fft import dct, dctn, idct, idctn
from scipy.ndimage import label

from grid import SIDES, apply, divergence, interior
from interface import jump_faces, solve_faces


def solve(density, solid, rhs):
    """One connected fluid, velocity inlet at low X, zero pressure at high X."""
    n = len(density)
    if not np.all(np.isfinite(density) & (density > 0)):
        raise ValueError("expected positive finite densities")
    if any(np.any(np.take(solid, [0, -1], axis=d)) for d in range(3)):
        raise ValueError("obstacle touches exterior")
    if label(~solid)[1] != 1:
        raise ValueError("disconnected fluid")
    if np.any(rhs[solid]):
        raise ValueError("source in a solid cell")

    # Type IV across X (Neumann to half-cell Dirichlet), type II on Y and Z.
    k = np.arange(n)
    x = 4 * np.sin(np.pi * (k + 0.5) / (2 * n)) ** 2
    side = 4 * np.sin(np.pi * k / (2 * n)) ** 2
    inverse = 1 / (x[:, None, None] + side[None, :, None] + side[None, None, :])
    solves = 0

    def poisson(source):
        nonlocal solves
        solves += 1
        modes = dctn(source, axes=(1, 2), norm="ortho", overwrite_x=True)
        modes = dct(modes, type=4, axis=0, norm="ortho", overwrite_x=True)
        modes *= inverse
        modes = idct(modes, type=4, axis=0, norm="ortho", overwrite_x=True)
        return idctn(modes, axes=(1, 2), norm="ortho", overwrite_x=True)

    # Specific volume is zero in the fictitious solid. Its face contrast has
    # opposite sign to the density contrast. At a wall the fluid-to-solid
    # contribution becomes -2*q_solid, and the solid equations force q_solid=0.
    specific_volume = 1 / density
    specific_volume[solid] = 0
    start, end, contrast = jump_faces(specific_volume)
    # Unit-interval divergence scales as n³ times the integrated cell residual.
    # The sealed experiment's 2e-13 face tolerance missed that check at 128³.
    q, count = solve_faces(rhs, (start, end, -contrast), poisson, rtol=2e-14)
    pressure = density * q
    pressure[solid] = 0
    return pressure, {"correction_faces": count, "poisson_solves": solves}


def scene(n, case):
    coords = (np.arange(n) + 0.5) / n
    x, y, z = np.ix_(coords, coords, coords)
    density = np.ones((n, n, n))
    if case == "baffle":
        # One-cell plate with a central hole and clearance around its edges.
        plate = (x == coords[n // 2]) & (abs(y - 0.5) < 0.4) & (abs(z - 0.5) < 0.4)
        solid = plate & ((y - 0.5) ** 2 + (z - 0.5) ** 2 > 0.09**2)
    elif case == "array":
        def distance(a):
            return np.minimum(abs(a - 0.3), abs(a - 0.7))

        solid = distance(x) ** 2 + distance(y) ** 2 + distance(z) ** 2 < 0.11**2
    elif case in ("sphere", "layers"):
        solid = (x - 0.45) ** 2 + (y - 0.5) ** 2 + (z - 0.5) ** 2 < 0.18**2
        if case == "layers":
            density[:, :, : n // 2] = 1000.0
            density[:, :, n // 2 :] = 1.2
    else:
        raise ValueError("unknown scene")
    # The native constructor starts with only the inlet faces moving. It
    # uses a unit projection interval and homogeneous pressure data.
    rhs = np.zeros_like(density)
    rhs[0] = 1 / n**2
    return density, solid, rhs


def check(density, solid, rhs, pressure):
    """Check the physical blocked stencil directly, without fictitious cells."""
    n = len(density)
    weights = []
    velocity = []
    for axis, (low, high) in enumerate(SIDES):
        blocked = solid[low] | solid[high]
        rho = 0.5 * (density[low] + density[high])
        weights.append(np.where(blocked, 0, 1 / (n * rho)))
        shape = [n] * 3
        shape[axis] += 1
        faces = np.zeros(shape)
        faces[interior(axis)] = np.where(
            blocked, 0, -n * np.diff(pressure, axis=axis) / rho
        )
        velocity.append(faces)
    velocity[0][0] = 1.0
    velocity[0][-1] = 2 * n * pressure[-1] / density[-1]
    product = apply(weights, pressure)
    product[-1] += 2 * pressure[-1] / (n * density[-1])
    product[solid] = pressure[solid]
    residual = rhs - product
    rhs_norm = np.linalg.norm(rhs)
    norm = np.linalg.norm(residual)
    predicted = np.max(np.abs(residual)) * n**3
    actual = np.max(np.abs(divergence(velocity)))
    metrics = {
        "residual_l2": float(norm),
        "predicted_divergence_s_inv": float(predicted),
        "divergence_s_inv": float(actual),
        "outlet_m3_s": float(velocity[0][-1].mean()),
    }
    if not (
        norm <= max(1e-12, 1e-11 * rhs_norm)
        and predicted <= 1e-8
        and actual <= 1e-8
        and np.all(pressure[solid] == 0)
    ):
        raise ValueError(f"blocked projection failed: {metrics}")
    return velocity, metrics


CASES = ("sphere", "array", "layers", "baffle")


def run(n, case):
    inputs = scene(n, case)
    start = perf_counter()
    pressure, work = solve(*inputs)
    elapsed = perf_counter() - start
    _, metrics = check(*inputs, pressure)
    return dict(case=case, size=n, seconds=elapsed, **work, **metrics)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--size", type=int, choices=(16, 32, 64, 128), default=32)
    parser.add_argument("--case", choices=CASES)
    args = parser.parse_args()
    for name in (args.case,) if args.case else CASES:
        print(json.dumps(run(args.size, name), allow_nan=False), flush=True)
