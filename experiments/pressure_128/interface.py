"""Sealed-cube pressure and a shared matrix-free face correction solve."""

import numpy as np
from scipy.fft import dctn, idctn
from scipy.sparse.linalg import LinearOperator, gmres

from grid import SIDES


def jump_faces(field):
    """Oriented relative jumps in density or specific volume on interior faces."""
    indices = np.arange(field.size).reshape(field.shape)
    pairs = []
    for low, high in SIDES:
        changed = field[low] != field[high]
        pairs.append((indices[low][changed], indices[high][changed]))
    start, end = (np.concatenate(parts) for parts in zip(*pairs))
    a, b = field.flat[start], field.flat[end]
    return start, end, (a - b) / (a + b)


def solve(fixture):
    pressure, details = solve_centered(fixture.density, fixture.rhs)
    pressure -= pressure[0, 0, 0]
    return pressure, details


def solve_centered(density, rhs):
    """Return the sealed-cube solution with mean(p/rho) = 0, before re-gauging."""
    n = len(density)
    if not np.all(np.isfinite(density) & (density > 0)):
        raise ValueError("expected positive finite cell densities")
    budget = 64 * np.finfo(float).eps * np.abs(rhs).sum()
    if not np.isfinite(budget) or abs(rhs.sum()) > budget:
        raise ValueError("incompatible sealed-box RHS")

    # In units of h, the uniform operator has Neumann eigenvalues on cell centres.
    eigen = 4 * np.sin(np.pi * np.arange(n) / (2 * n)) ** 2
    x, y, z = np.ix_(eigen, eigen, eigen)
    reciprocal = x + y + z
    reciprocal[0, 0, 0] = np.inf
    np.reciprocal(reciprocal, out=reciprocal)
    solves = 0

    def poisson(source):
        nonlocal solves
        solves += 1
        modes = dctn(source, norm="ortho", overwrite_x=True)
        modes *= reciprocal
        return idctn(modes, norm="ortho", overwrite_x=True)

    q, count = solve_faces(rhs, jump_faces(density), poisson)
    return density * q, {"jump_faces": count, "poisson_solves": solves}


def solve_faces(rhs, faces, poisson, *, rtol=2e-13):
    """Use the chosen unit-box inverse and per-face contrast to recover q."""
    n = len(rhs)
    start, end, contrast = faces

    def trace(q):
        return contrast * (q.flat[start] + q.flat[end])

    def scatter(jumps):
        # Several faces can meet at one voxel, including within an axis.
        source = np.zeros_like(rhs, order="C")
        np.add.at(source.ravel(), start, jumps)
        np.subtract.at(source.ravel(), end, jumps)
        return source

    # q = p/rho. Each scaled face flux is q_i - q_j + contrast*(q_i + q_j).
    # Eliminate q, iterating only on the last term. Every scatter sums to zero.
    count = len(start)
    if count:

        def product(jumps):
            return jumps + trace(poisson(scatter(jumps)))

        system = LinearOperator((count, count), matvec=product, dtype=np.float64)
        target = trace(poisson(rhs * n))
        jumps, info = gmres(system, target, rtol=rtol, restart=40, maxiter=5)
        if info:
            raise ArithmeticError("interface GMRES did not converge")
        source = rhs * n - scatter(jumps)
    else:
        source = rhs * n
    return poisson(source), count
