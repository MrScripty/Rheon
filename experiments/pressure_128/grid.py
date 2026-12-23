"""Manufactured binary64 MAC projection in a unit cube with sealed walls."""

import numpy as np

DT = 0.002
RESIDUAL_LIMIT = 1e-11
DIVERGENCE_LIMIT = 1e-8


def sides(axis):
    low, high = [slice(None)] * 3, [slice(None)] * 3
    low[axis], high[axis] = slice(None, -1), slice(1, None)
    return tuple(low), tuple(high)


SIDES = tuple(sides(axis) for axis in range(3))


def interior(axis):
    indices = [slice(None)] * 3
    indices[axis] = slice(1, -1)
    return tuple(indices)


def apply(weights, pressure):
    """Integrated positive pressure stencil, with each internal face visited once."""
    result = np.zeros_like(pressure)
    for axis, (low, high) in enumerate(SIDES):
        flux = weights[axis] * (pressure[high] - pressure[low])
        result[low] -= flux
        result[high] += flux
    return result


def divergence(velocity):
    n = velocity[0].shape[1]
    return n * sum(np.diff(face, axis=axis) for axis, face in enumerate(velocity))


def corrected_faces(predictor, density, pressure):
    velocity = []
    for axis, (low, high) in enumerate(SIDES):
        corrected = predictor[axis].copy()
        face_density = 0.5 * (density[low] + density[high])
        corrected[interior(axis)] -= (
            DT * len(density) * np.diff(pressure, axis=axis) / face_density
        )
        velocity.append(corrected)
    return velocity


class Fixture:
    def __init__(self, n, case):
        self.n = n
        coords = (np.arange(n) + 0.5) / n
        x, y, z = np.ix_(coords, coords, coords)
        if case in ("sphere", "diffuse", "bubble"):
            radius2 = (x - 0.43) ** 2 + (y - 0.55) ** 2 + (z - 0.51) ** 2
            if case == "diffuse":
                # A four-cell-wide transition centred on the original sphere.
                fraction = np.clip(0.5 + (0.28 - np.sqrt(radius2)) * n / 4, 0, 1)
                self.density = fraction * 1000.0 + (1 - fraction) * 1.2
            elif case == "bubble":
                self.density = np.where(radius2 < 0.28**2, 1.2, 1000.0)
            else:
                self.density = np.where(radius2 < 0.28**2, 1000.0, 1.2)
        elif case == "layers":
            self.density = np.broadcast_to(np.where(z < 0.5, 1000.0, 1.2), (n, n, n))
        elif case == "uniform":
            self.density = np.broadcast_to(1.0, (n, n, n))
        else:
            raise ValueError(f"unknown fixture {case}")

        if case == "uniform":
            # Three distinct 3D cosine modes, all resolved on the smallest grid.
            self.pressure = np.zeros((n, n, n))
            for amplitude, modes in [
                (1.0, (1, 2, 3)),
                (0.4, (4, 1, 3)),
                (-0.7, (3, 5, 2)),
            ]:
                modes = tuple(k * (n // 8) for k in modes)
                wave = np.cos(np.pi * modes[0] * x) * np.cos(np.pi * modes[1] * y)
                self.pressure += amplitude * wave * np.cos(np.pi * modes[2] * z)
        else:
            self.pressure = np.sin(
                3 * x + 5 * y * z + 7 * z * z
            ) + 0.02 * np.random.default_rng(17).standard_normal((n, n, n))
        self.pressure -= self.pressure.mean()

        # A discrete curl supplies nonzero target velocity with zero normal wall flux.
        edge = np.sin(np.pi * np.arange(n + 1) / n)
        edge[[0, -1]] = 0.0
        stream = 0.1 * edge[:, None] * edge[None, :]
        self.target = (
            n * np.diff(stream, axis=1)[:, :, None],
            -n * np.diff(stream, axis=0)[:, :, None],
            0.0,
        )
        self.weights = []
        self.predictor = []
        for axis, (low, high) in enumerate(SIDES):
            face_density = 0.5 * (self.density[low] + self.density[high])
            self.weights.append(1 / (n * face_density))
            shape = [n] * 3
            shape[axis] += 1
            face = np.broadcast_to(self.target[axis], shape).copy()
            face[interior(axis)] += (
                DT * n * np.diff(self.pressure, axis=axis) / face_density
            )
            self.predictor.append(face)
        self.rhs = -divergence(self.predictor) / (DT * n**3)

    def verify(self, pressure):
        """Check both the cell equation and the independently corrected physical faces."""
        diff = pressure - self.pressure
        pressure_error = float(np.max(np.abs(diff - diff.mean())))
        residual = self.rhs - apply(self.weights, pressure)
        relative = float(np.linalg.norm(residual) / np.linalg.norm(self.rhs))
        velocity = corrected_faces(self.predictor, self.density, pressure)
        velocity_error = max(
            float(np.max(np.abs(corrected - target)))
            for corrected, target in zip(velocity, self.target)
        )
        div = float(np.max(np.abs(divergence(velocity))))
        metrics = dict(
            relative_residual=relative,
            pressure_error_pa=pressure_error,
            velocity_error_m_s=velocity_error,
            divergence_s_inv=div,
        )
        if not (
            relative <= RESIDUAL_LIMIT
            and pressure_error <= 1e-7
            and velocity_error <= 1e-8
            and div <= DIVERGENCE_LIMIT
        ):
            raise ValueError(f"3D projection checks failed: {metrics}")
        return metrics
