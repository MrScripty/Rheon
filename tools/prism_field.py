"""Cartesian samples of the fitted startup solution on the two prism meshes.

Both windows last 62.5 ms. Pressures use interval means, velocities the
midpoint of the two endpoint solutions as in the fitted wall calculation.
"""

import math
from pathlib import Path
from tempfile import NamedTemporaryFile
from typing import NamedTuple
from zipfile import BadZipFile

import numpy as np

import diamond_fem
from cut_prism_reference import Square
from prism_reference import Integrator, _check_steps, mesh, speed


class Case(NamedTuple):
    shape: str
    divisions: int
    steps: int
    grading: float
    shift_m: float

    def model(self):
        _check_steps(self.steps)
        if self.shape == "diamond":
            return diamond_fem.Model(self.divisions, self.grading, shift_x=self.shift_m)
        if self.shape == "square":
            return Square(
                *mesh(self.divisions, self.grading, self.shift_m), shift_x=self.shift_m
            )
        raise ValueError("Unknown prism orientation")


_WINDOWS = ("ramp", "hold")
_FORMAT = "rheon-prism-fields-1"
_WALL_EPS_M = 8 * np.finfo(float).eps


def _points(x_m, y_m):
    x, y = np.broadcast_arrays(np.asarray(x_m, float), np.asarray(y_m, float))
    if not np.all((x >= 0) & (x <= 2) & (y >= 0) & (y <= 1)):
        raise ValueError("Expected finite coordinates in the 2 m by 1 m duct")
    return x, np.minimum(y, 1 - y), np.where(y > 0.5, -1.0, 1.0)


def _square_grid(xy, values):
    # The rectangular model removes the interior nodes of the prism.
    x, i = np.unique(xy[:, 0], return_inverse=True)
    y, j = np.unique(xy[:, 1], return_inverse=True)
    grid = np.full((len(y), len(x), values.shape[1]), np.nan)
    grid[j, i] = values
    return grid


def _element(edges, q):
    return np.clip(np.searchsorted(edges, q, side="right") - 1, 0, len(edges) - 2)


def _local(q, edges, index, scale=1.0):
    # Form the physical edges as the mesh does. Dividing y by h(x) first
    # can magnify a roundoff error at a knot by the inverse element width.
    lo, hi = edges[index], edges[index + 1]
    a, b = lo * scale, hi * scale
    mid = 0.5 * (lo + hi) * scale
    return np.where(q == mid, 0.5, (q - a) / (b - a))


def _basis(t, degree):
    if degree == 1:
        return np.stack((1 - t, t), axis=-1)
    return np.stack(((1 - t) * (1 - 2 * t), 4 * t * (1 - t), t * (2 * t - 1)), axis=-1)


class Field:
    """One time window. The eight bands and total are signed X forces in N.

    Element edges are x in metres and t in metres (square) or y/h(x) (diamond).
    """

    def __init__(self, case, window, model, pressure, velocity):
        self.case = case
        self.window = window
        self._pressure = pressure
        self._velocity = velocity
        self.pressure_n = 2 * model.surface(velocity, pressure)[0]
        self.bands_n = 2 * model.wall_bins(velocity, pressure).reshape(8, 2)[:, 0]
        if not math.isclose(
            self.bands_n.sum(), self.pressure_n, abs_tol=1e-11, rel_tol=1e-11
        ):
            raise ArithmeticError(
                "Pressure bands do not recover the full surface integral"
            )
        self._center = 0.75 + case.shift_m
        self.x = np.unique(model.pressure_xy[:, 0])
        u = velocity.reshape(2, -1).T
        if case.shape == "diamond":
            # Rows in the mapped model follow the strip coordinate t.
            # At X = 0 the roof is 0.5 m high and y = t / 2.
            n = len(self.x)
            y = model.pressure_xy[:, 1].reshape(-1, n)
            self._roof = y[-1].copy()
            self.t = 2 * y[:, 0]
            self._p = pressure.reshape(-1, n, 1)
            self._u = u.reshape(-1, 2 * n - 1, 2)
        elif case.shape == "square":
            self._roof = None
            self._left, self._right = 0.625 + case.shift_m, 0.875 + case.shift_m
            self.t = np.unique(model.pressure_xy[:, 1])
            self._p = _square_grid(model.pressure_xy, pressure[:, None])
            self._u = _square_grid(model.velocity_xy, u)
        else:
            raise ValueError("Unknown prism orientation")

    def _offset(self, x, y):
        """Lower-half vector from a dry point to a nearest face, zero in fluid."""
        if self._roof is not None:
            depth = np.maximum(0.0, y - np.interp(x, self.x, self._roof))
            return np.where(x <= self._center, -0.5, 0.5) * depth, -0.5 * depth
        left = x - self._left
        right = self._right - x
        depth = np.maximum(0.0, np.minimum(np.minimum(left, right), y - 0.375))
        vertical = np.minimum(left, right) <= y - 0.375
        dx = np.where(left <= right, -depth, depth)
        return np.where(vertical, dx, 0.0), np.where(vertical, 0.0, -depth)

    def inside(self, x_m, y_m):
        """Mask prism interiors. Accept roundoff at the wall as a tangency."""
        x, y, _ = _points(x_m, y_m)
        return np.hypot(*self._offset(x, y)) > _WALL_EPS_M

    def _interpolate(self, x, y, grid, degree):
        if self._roof is None:
            x = np.where(np.abs(x - self._left) <= _WALL_EPS_M, self._left, x)
            x = np.where(np.abs(x - self._right) <= _WALL_EPS_M, self._right, x)
            y = np.where(np.abs(y - 0.375) <= _WALL_EPS_M, 0.375, y)
            height = 1.0
        else:
            height = np.interp(x, self.x, self._roof)
            y = np.where(np.abs(y - height) <= _WALL_EPS_M, height, y)
        i = _element(self.x, x)
        j = _element(self.t, y / height)
        if self._roof is None:
            # At the left and bottom faces choose the incident fluid element.
            i = np.where(x == self._left, i - 1, i)
            j = np.where(y == 0.375, j - 1, j)
        xi = _local(x, self.x, i)
        eta = _local(y, self.t, j, height)
        indices = np.arange(degree + 1)
        nodes = grid[
            degree * j[..., None, None] + indices[:, None],
            degree * i[..., None, None] + indices,
        ]
        result = np.einsum(
            "...ijk,...i,...j->...k", nodes, _basis(eta, degree), _basis(xi, degree)
        )
        if not np.isfinite(result).all():
            raise ArithmeticError("Sample outside fitted fluid elements")
        return result

    def sample(self, x_m, y_m, extension="constant"):
        """Q1 pressure in Pa for broadcast X,Y coordinates in metres.

        Inside the solid, 'constant' uses the nearest face trace and 'mirror'
        samples at equal distance into fluid. Exact ties favour the upstream
        diamond slope or a vertical square face, then the upstream face.
        Midline ties use the lower half by symmetry.
        """
        if extension not in ("constant", "mirror"):
            raise ValueError("Expected constant or mirror pressure extension")
        x, y, _ = _points(x_m, y_m)
        dx, dy = self._offset(x, y)
        factor = 2 if extension == "mirror" else 1
        return self._interpolate(x + factor * dx, y + factor * dy, self._p, 1)[..., 0]

    def velocity(self, x_m, y_m):
        """Q2 mean (ux, uy) in m/s at fluid points, including wall traces."""
        x, y, sign = _points(x_m, y_m)
        dx, dy = self._offset(x, y)
        if np.any(np.hypot(dx, dy) > _WALL_EPS_M):
            raise ValueError("Velocity requested inside the prism")
        u = self._interpolate(x + dx, y + dy, self._u, 2)
        return u[..., 0], sign * u[..., 1]


def solve(shape, divisions, steps, grading=3.5, shift_m=0.0):
    """Return fields keyed by 'ramp' and 'hold' for the fitted reference."""
    case = Case(shape, divisions, steps, float(grading), float(shift_m))
    model = case.model()
    flow = Integrator(model, steps)
    current = older = np.zeros(flow.size)
    fields = {}
    count = steps // 2
    for index, window in enumerate(_WINDOWS):
        p = np.zeros(len(model.pressure_xy))
        u = np.zeros(flow.size)
        for step in range(index * count + 1, (index + 1) * count + 1):
            nxt, pressure, convection = flow.advance(
                current, older, speed(step / steps)
            )
            flow.interval(step, current, nxt, pressure, convection)
            p += pressure
            u += 0.5 * (nxt + current)
            older, current = current, nxt
        fields[window] = Field(case, window, model, p / count, u / count)
    return fields


def save(path, fields):
    """Atomically publish a local, disposable cache of both fitted windows."""
    if set(fields) != set(_WINDOWS):
        raise ValueError("Expected both ramp and hold fields")
    case = fields["ramp"].case
    arrays = {"format": _FORMAT, **case._asdict()}
    for window in _WINDOWS:
        field = fields[window]
        if field.case != case or field.window != window:
            raise ValueError("Mismatched prism cases or windows")
        arrays[window + "_pressure"] = field._pressure
        arrays[window + "_velocity"] = field._velocity
        arrays[window + "_bands"] = field.bands_n
    path = Path(path)
    with NamedTemporaryFile(dir=path.parent, delete=False) as temp:
        stage = Path(temp.name)
        try:
            np.savez(temp, allow_pickle=False, **arrays)
            temp.close()
            load(stage)
            stage.replace(path)
        finally:
            stage.unlink(missing_ok=True)


def _decode(data):
    def scalar(key, kind):
        value = data[key]
        if value.ndim or value.dtype.kind != kind:
            raise ValueError(f"Invalid prism metadata {key}")
        return value.item()

    if scalar("format", "U") != _FORMAT:
        raise ValueError("Unsupported prism field format")
    keys = {"format", *Case._fields}
    keys.update(
        f"{w}_{var}" for w in _WINDOWS for var in ("pressure", "velocity", "bands")
    )
    if sorted(data.files) != sorted(keys):
        raise ValueError("Unexpected prism field members")
    case = Case(
        *(scalar(k, kind) for k, kind in zip(Case._fields, "Uiiff", strict=True))
    )
    model = case.model()
    fields = {}
    for window, speed_m_s in zip(_WINDOWS, (0.125, 0.25), strict=True):
        p, u, bands = (
            data[f"{window}_{key}"] for key in ("pressure", "velocity", "bands")
        )
        for arr, count in (
            (p, len(model.pressure_xy)),
            (u, 2 * len(model.velocity_xy)),
            (bands, 8),
        ):
            if (
                arr.dtype != np.float64
                or arr.shape != (count,)
                or not np.isfinite(arr).all()
            ):
                raise ValueError(f"Invalid {window} fitted values")
        fixed = np.setdiff1d(model.constrained, model.inlet)
        if (
            not np.allclose(u[model.inlet], speed_m_s, rtol=0, atol=1e-13)
            or np.any(u[fixed] != 0)
            or not (np.max(np.abs(model.divergence @ u)) < 1e-9)
        ):
            raise ValueError(f"Invalid {window} velocity constraints")
        field = Field(case, window, model, p, u)
        if not np.allclose(bands, field.bands_n, rtol=1e-11, atol=1e-11):
            raise ValueError(f"Invalid {window} pressure bands")
        fields[window] = field
    return fields


def load(path):
    """Reopen a version-1 local cache and validate against the fitted mesh."""
    try:
        data = np.load(path, allow_pickle=False)
        if not isinstance(data, np.lib.npyio.NpzFile):
            raise ValueError("Expected an NPZ prism archive")
        with data:
            return _decode(data)
    except (BadZipFile, EOFError, KeyError) as error:
        raise ValueError("Incomplete prism archive") from error
