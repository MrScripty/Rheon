"""Cell-centered multigrid corrections with a binary64 outer residual."""

import numpy as np

from grid import SIDES, apply


def prolong(coarse):
    fine = coarse
    for axis in range(3):
        line = np.moveaxis(fine, axis, 0)
        enlarged = np.empty((2 * len(line), *line.shape[1:]), dtype=line.dtype)
        enlarged[0] = line[0]
        enlarged[-1] = line[-1]
        enlarged[1:-1:2] = 0.75 * line[:-1] + 0.25 * line[1:]
        enlarged[2::2] = 0.25 * line[:-1] + 0.75 * line[1:]
        fine = np.moveaxis(enlarged, 0, axis)
    return fine


def restrict(fine):
    # Transpose of prolongation for an integrated (cell-volume weighted) RHS.
    coarse = fine
    for axis in reversed(range(3)):
        line = np.moveaxis(coarse, axis, 0)
        reduced = 0.75 * (line[::2] + line[1::2])
        reduced[0] += 0.25 * line[0]
        reduced[-1] += 0.25 * line[-1]
        reduced[:-1] += 0.25 * line[2::2]
        reduced[1:] += 0.25 * line[1:-1:2]
        coarse = np.moveaxis(reduced, 0, axis)
    return coarse


def coarse_faces(weights):
    result = []
    for axis, weight in enumerate(weights):
        panels = np.moveaxis(weight, axis, 0)[1::2]
        # Four parallel fine panels per coarse face, twice the center distance.
        average = 0.5 * (
            panels[:, ::2, ::2]
            + panels[:, ::2, 1::2]
            + panels[:, 1::2, ::2]
            + panels[:, 1::2, 1::2]
        )
        result.append(np.moveaxis(average, 0, axis))
    return result


class Level:
    def __init__(self, weights, size):
        self.weights = weights
        diagonal = np.zeros((size,) * 3, dtype=weights[0].dtype)
        for weight, (low, high) in zip(weights, SIDES):
            diagonal[low] += weight
            diagonal[high] += weight
        self.relax = (2 / 3) / diagonal
        if size == 2:
            basis = np.eye(8, dtype=diagonal.dtype).reshape(8, 2, 2, 2)
            matrix = np.stack(
                [apply(weights, column).ravel() for column in basis], axis=1
            )
            # Add a rank-one mean constraint to the sealed-box Laplacian.
            mean_projector = np.full_like(matrix, diagonal.max() / 8)
            self.inverse = np.linalg.inv(matrix + mean_projector)
            self.child = None
        else:
            self.child = Level(coarse_faces(weights), size // 2)

    def cycle(self, rhs):
        if self.child is None:
            return (self.inverse @ rhs.ravel()).reshape(rhs.shape)
        guess = self.relax * rhs
        remainder = rhs - apply(self.weights, guess)
        guess += prolong(self.child.cycle(restrict(remainder)))
        guess += self.relax * (rhs - apply(self.weights, guess))
        return guess


def solve(fixture, dtype):
    weights = [w.astype(dtype, copy=False) for w in fixture.weights]
    hierarchy = Level(weights, fixture.n)
    pressure = np.zeros_like(fixture.rhs)
    rhs_norm = np.linalg.norm(fixture.rhs)
    cycles = 0
    for outer in range(16):
        residual = fixture.rhs - apply(fixture.weights, pressure)
        if np.linalg.norm(residual) <= 2e-12 * rhs_norm:
            return pressure, {
                "inner_precision": np.dtype(dtype).name,
                "v_cycles": cycles,
                "correction_solves": outer,
            }
        # Each correction starts from zero. Recompute and accumulate in f64
        # between corrections so a binary32 recurrence can reach f64 accuracy.
        residual = residual.astype(dtype, copy=False)
        residual -= residual.mean()
        inner_goal = 0.02 * np.linalg.norm(residual)
        correction = np.zeros_like(residual)
        direction = None
        previous = None
        for _ in range(100):
            preconditioned = hierarchy.cycle(residual)
            cycles += 1
            product = np.vdot(residual, preconditioned)
            if not product > 0:
                raise ArithmeticError("nonpositive preconditioned residual")
            if direction is None:
                direction = preconditioned
            else:
                direction *= product / previous
                direction += preconditioned
            applied = apply(weights, direction)
            curvature = np.vdot(direction, applied)
            if not curvature > 0:
                raise ArithmeticError("nonpositive pressure curvature")
            step = product / curvature
            correction += step * direction
            residual -= step * applied
            if np.linalg.norm(residual) <= inner_goal:
                break
            previous = product
        else:
            raise ArithmeticError("inner PCG iteration limit")
        pressure += correction
        pressure -= pressure.mean()
    raise ArithmeticError("outer iterative refinement limit")
