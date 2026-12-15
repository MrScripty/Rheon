"""Time-dependent mixed finite-element reference for a spanning square prism.

Run with one mesh division count and an even number of time steps, e.g.
    python3 tools/prism_reference.py 8 128
The output contains mean forces over equal intervals on the whole cylinder.
See docs/implementation/voxel-prism-drag.md for the comparison protocol.
"""

import argparse
import csv
import math
import sys

import numpy as np
from scipy.sparse import block_diag, bmat, diags
from scipy.sparse.linalg import splu

from prism_fem import Model


def mesh(divisions, grading, shift_m):
    """Fit both bottom corners of the square and grade towards them."""
    if (
        type(divisions) is not int
        or not 2 <= divisions <= 32
        or not 1 <= grading <= 4
        or not -0.375 <= shift_m <= 0.375
    ):
        raise ValueError("Expected divisions 2..32, grading 1..4 and |shift| ≤ 0.375 m")

    def segment(a, b, count, reverse=False):
        s = np.linspace(0.0, 1.0, count * divisions + 1)
        t = 1 - (1 - s) ** grading if reverse else s**grading
        nodes = a + (b - a) * t
        nodes[-1] = b
        return nodes[:-1]

    lft, mid, right = 0.625 + shift_m, 0.75 + shift_m, 0.875 + shift_m
    x = np.r_[
        segment(0, lft, 2, True),
        segment(lft, mid, 1),
        segment(mid, right, 1, True),
        segment(right, 2, 3),
        2.0,
    ]
    y = np.r_[segment(0, 0.375, 2, True), segment(0.375, 0.5, 1), 0.5]
    return x, y


def _check_steps(steps):
    if type(steps) is not int or not 4 <= steps <= 8192 or steps % 2:
        raise ValueError("Expected an even step count from 4 through 8192")


def speed(fraction):
    s = min(1.0, 2 * fraction)
    return 0.25 * s**2 * (3 - 2 * s)


class Integrator:
    """Crank-Nicolson strain, extrapolated midpoint advection, endpoint flux.

    Solve the coupled saddle system without pressure splitting. Scale both
    variables since the smallest corner elements can be highly anisotropic.
    The outlet traction fixes the pressure datum.
    """

    def __init__(self, model, steps):
        _check_steps(steps)
        self.model = model
        self.steps = steps
        self.dt = 0.125 / steps
        self.size = 2 * model.mass.shape[0]
        self.mass_rate = block_diag([model.mass] * 2, format="csr") / self.dt
        left = self.mass_rate + 0.5 * model.stiffness
        self.right = self.mass_rate - 0.5 * model.stiffness
        self.free = np.setdiff1d(np.arange(self.size), model.constrained)
        self.inlet = np.zeros(self.size)
        self.inlet[model.inlet] = 1
        self.lift = np.r_[left @ self.inlet, -model.divergence @ self.inlet]
        vel = left[self.free][:, self.free]
        div = model.divergence[:, self.free]
        su = 1 / np.sqrt(vel.diagonal())
        rows = div @ diags(su)
        sp = 1 / np.sqrt(rows.multiply(rows).sum(axis=1).A1)
        self.scale = np.r_[su, sp]
        mat = bmat([[vel, -div.T], [-div, None]], format="csc")
        scaling = diags(self.scale)
        self.lu = splu((scaling @ mat @ scaling).tocsc(), permc_spec="MMD_AT_PLUS_A")

    def advance(self, current, older, end):
        """Return endpoint velocity, mean pressure and integrated convective load."""
        convective = self.model.reservoir_convection(1.5 * current - 0.5 * older)
        rhs = self.right @ current - convective
        rhs = np.r_[
            rhs[self.free] - end * self.lift[self.free], -end * self.lift[self.size :]
        ]
        result = self.scale * self.lu.solve(self.scale * rhs)
        nxt = end * self.inlet
        nxt[self.free] = result[: len(self.free)]
        return nxt, result[len(self.free) :], convective

    def interval(self, step, current, nxt, pressure, convective):
        model, dt = self.model, self.dt
        midpoint = 0.5 * (current + nxt)
        # Residual on a row which tests +X at the wall gives the force
        # of the solid on the fluid. Reverse it for the load on the prism.
        residual = (
            self.mass_rate @ (nxt - current)
            + model.stiffness @ midpoint
            - model.divergence.T @ pressure
            + convective
        )
        weak = -2 * np.sum(residual[model.solid])
        p, shear = model.surface(midpoint, pressure)
        inlet = 0.5 * dt * (speed((step - 1) / self.steps) + speed(step / self.steps))
        outlet = 2 * dt * model.outlet_flux(midpoint)
        defect = np.max(abs(model.divergence @ nxt))
        # Independent global momentum balance, using the sum of the
        # horizontal equations and the reaction on the inlet.
        m = self.size // 2
        storage = np.sum(model.mass @ (nxt[:m] - current[:m])) / dt
        balance = 2 * (np.sum(residual[model.inlet]) - storage - np.sum(convective[:m]))
        if not (
            np.isfinite(pressure).all()
            and np.isfinite(nxt).all()
            and np.max(abs(residual[self.free])) < 1e-9
            and abs(balance - weak) < 1e-8
            and defect < 1e-9
            and abs(inlet - outlet) < 1e-10 * dt
            and all(math.isfinite(v) for v in (p, shear, weak))
        ):
            raise ArithmeticError(
                f"Flux, residual or reaction check failed on step {step}"
            )
        return dict(
            step=step,
            time_s=step * dt,
            dt_s=dt,
            pressure_n=2 * p,
            shear_n=2 * shear,
            weak_drag_n=float(weak),
            inlet_m3=inlet,
            outlet_m3=outlet,
            divergence_m2_s=float(defect),
        )

    def history(self):
        current = older = np.zeros(self.size)
        for step in range(1, self.steps + 1):
            nxt, pressure, convective = self.advance(
                current, older, speed(step / self.steps)
            )
            yield self.interval(step, current, nxt, pressure, convective)
            older, current = current, nxt


def reference(divisions, steps, grading=2.5, shift_m=0.0):
    edges = mesh(divisions, grading, shift_m)
    _check_steps(steps)
    flow = Integrator(Model(*edges, shift_x=shift_m), steps)
    return [
        dict(divisions=divisions, grading=grading, steps=steps, shift_m=shift_m, **row)
        for row in flow.history()
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("divisions", type=int)
    parser.add_argument("steps", type=int)
    parser.add_argument("--grading", type=float, default=2.5)
    parser.add_argument("--shift-m", type=float, default=0.0)
    args = parser.parse_args()
    try:
        rows = reference(**vars(args))
    except (ValueError, ArithmeticError, RuntimeError) as exc:
        parser.error(str(exc))
    writer = csv.DictWriter(sys.stdout, fieldnames=list(rows[0]), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
