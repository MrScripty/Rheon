"""Rank-capped pressure CG in binary tensor-train coordinates of cosine modes."""

import numpy as np
from scipy.fft import dctn, idctn
from scipy.linalg import svd

MAX_RANK = 16
ROUND_TOL = 2e-14


def retained_rank(singular, local_tolerance):
    tails = np.cumsum(singular[::-1] ** 2)[::-1]
    return min(MAX_RANK, max(1, int(np.count_nonzero(tails > local_tolerance**2))))


def encode(values, bits):
    """Split the flattened binary address from most to least significant bit."""
    remainder = values
    tolerance = ROUND_TOL * np.linalg.norm(values) / np.sqrt(bits - 1)
    cores = []
    rank = 1
    for _ in range(bits - 1):
        matrix = remainder.reshape(2 * rank, -1)
        left, sigma, right = svd(matrix, full_matrices=False, check_finite=False)
        next_rank = retained_rank(sigma, tolerance)
        cores.append(left[:, :next_rank].copy().reshape(rank, 2, next_rank))
        remainder = sigma[:next_rank, None] * right[:next_rank]
        rank = next_rank
    cores.append(remainder.reshape(rank, 2, 1))
    return cores


def decode(cores, shape):
    result = cores[0][0]
    for core in cores[1:]:
        result = (result @ core.reshape(core.shape[0], -1)).reshape(-1, core.shape[2])
    return result.reshape(shape)


def rounded(cores):
    """Orthogonalize to the left, then truncate right-to-left at bond SVDs."""
    for i in range(len(cores) - 1):
        left, _, right = cores[i].shape
        q, r = np.linalg.qr(cores[i].reshape(2 * left, right))
        cores[i] = q.reshape(left, 2, -1)
        cores[i + 1] = np.tensordot(r, cores[i + 1], axes=1)
    tolerance = ROUND_TOL * np.linalg.norm(cores[-1]) / np.sqrt(len(cores) - 1)
    for i in reversed(range(1, len(cores))):
        left, _, right = cores[i].shape
        u, sigma, v = svd(cores[i].reshape(left, 2 * right), full_matrices=False)
        keep = retained_rank(sigma, tolerance)
        cores[i] = v[:keep].copy().reshape(keep, 2, right)
        cores[i - 1] = cores[i - 1] @ (u[:, :keep] * sigma[:keep])
    return cores


def add(first, factor, second):
    """Exact block-sum representation before rounding to the experiment budget."""
    result = [np.concatenate((first[0], factor * second[0]), axis=2)]
    for a, b in zip(first[1:-1], second[1:-1]):
        al, _, ar = a.shape
        bl, _, br = b.shape
        block = np.zeros((al + bl, 2, ar + br))
        block[:al, :, :ar] = a
        block[al:, :, ar:] = b
        result.append(block)
    result.append(np.concatenate((first[-1], second[-1]), axis=0))
    return rounded(result)


def multiply(first, second):
    result = []
    for a, b in zip(first, second):
        product = np.einsum("aib,cid->acibd", a, b)
        result.append(product.reshape(a.shape[0] * b.shape[0], 2, -1))
    return rounded(result)


def dot(first, second):
    contraction = np.ones((1, 1))
    for a, b in zip(first, second):
        contraction = np.einsum("ac,aib,cid->bd", contraction, a, b, optimize=True)
    return contraction.item()


def solve(fixture):
    n = fixture.n
    if not np.all(fixture.density == 1.0):
        raise ValueError("tensor train fixture requires unit density")
    bits = 3 * (n.bit_length() - 1)
    shape = (n, n, n)
    modes = dctn(fixture.rhs, norm="ortho")
    modes[0, 0, 0] = 0.0
    rhs = encode(modes, bits)
    input_error = np.linalg.norm(decode(rhs, shape) - modes) / np.linalg.norm(modes)
    if input_error > 2e-12:
        raise ValueError("rank budget cannot represent the pressure RHS")
    eigen = (4 / n) * np.sin(np.pi * np.arange(n) / (2 * n)) ** 2
    x, y, z = np.ix_(eigen, eigen, eigen)
    symbol = encode(x + y + z, bits)

    # All stencil products, updates and dot products in CG use train cores.
    residual = direction = rhs
    squared = initial = dot(rhs, rhs)
    pressure = [np.zeros_like(rhs[0]), *rhs[1:]]
    for iteration in range(1, 41):
        applied = multiply(symbol, direction)
        curvature = dot(direction, applied)
        if not curvature > 0:
            raise ArithmeticError("nonpositive tensor CG curvature")
        step = squared / curvature
        pressure = add(pressure, step, direction)
        residual = add(residual, -step, applied)
        new_squared = dot(residual, residual)
        if new_squared <= initial * (2e-12) ** 2:
            reconstructed = idctn(decode(pressure, shape), norm="ortho")
            return reconstructed, dict(
                iterations=iteration,
                binary_axes=bits,
                max_solution_rank=max(c.shape[2] for c in pressure),
                pressure_core_values=sum(c.size for c in pressure),
                dense_pressure_values=n**3,
                rhs_compression_error=float(input_error),
            )
        direction = add(residual, new_squared / squared, direction)
        squared = new_squared
    raise ArithmeticError("tensor CG iteration limit")
