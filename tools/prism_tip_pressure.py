"""Estimate the integrated pressure load near a 45-degree prism's Y tips.

The Stokes modes below are an independent diagnostic on pressure samples.
No force from the fit enters the simulation. All lengths in the fit are
in cell widths and all pressures are in pascals.
"""

import math

import numpy as np
from scipy.optimize import brentq

import prism_flux


_HALF_ANGLE = 3 * math.pi / 4


def _exponent(sign, lo, hi):
    # No-slip conditions on both rays of the 270 degree fluid wedge.
    return brentq(lambda p: math.sin(2 * _HALF_ANGLE * p) - sign * p, lo, hi)


_ODD = _exponent(1, 0.5, 0.6)
_EVEN = _exponent(-1, 0.8, 0.95)


def _fit(x, y, pressure, outer, radius):
    """Return two signed force estimates per h and metre of span.

    The two wall integrals have equal length and opposite X normals.
    Only the terms odd in x survive. Evaluate their integrals analytically
    to avoid sampling the singular point at the vertex.
    """
    distance = np.hypot(x, y)
    keep = (distance >= 1) & (distance <= outer) & (y > -abs(x))
    r, x, y, p = (v[keep] for v in (distance, x, y, pressure))
    theta = np.arctan2(x, y)
    a, b = _ODD - 1, _EVEN - 1
    basis = np.column_stack(
        (
            np.ones_like(r),
            x,
            y,
            r**a * np.sin(a * theta) / math.sin(a * _HALF_ANGLE),
            r**b * np.cos(b * theta) / math.cos(b * _HALF_ANGLE),
        )
    )
    result = {"cells": len(r)}
    if len(r) < 5 or not np.isfinite(p).all():
        raise ValueError("Invalid pressure samples for tip fit")
    # Remove the arbitrary pressure level before factoring the system.
    p = p - p.mean()
    for name, columns in (("linear", 3), ("modes", 5)):
        mat = basis[:, :columns]
        coeff, _, rank, sigma = np.linalg.lstsq(mat, p, rcond=None)
        if rank != columns:
            raise ValueError("Rank deficient pressure fit")
        force = -0.5 * coeff[1] * radius**2
        if columns == 5:
            force -= math.sqrt(2) * coeff[3] * radius**_ODD / _ODD
        result[name] = dict(
            force_per_h=float(force),
            condition=float(sigma[0] / sigma[-1]),
            rms_pa=float(np.linalg.norm(mat @ coeff - p) / math.sqrt(len(r))),
        )
    return result


def supported(run):
    """Keep both four-cell sampling regions clear of other tips and boundaries."""
    n = run["n"]
    x = 0.75 * n + run["shift_x_cells"]
    return run["shape"] == "diamond" and n >= 32 and 4 < x < 2 * n - 4


def compare(run, field, data, loads):
    """Compare the same fitted trace on solver and independent field samples."""
    n = run["n"]
    shift = run["shift_x_cells"] / n
    if (
        not supported(run)
        or field.case.shape != "diamond"
        or not math.isclose(shift, field.case.shift_m, abs_tol=1e-13, rel_tol=0)
        or field.case.steps % run["steps"]
    ):
        raise ValueError("Expected matching diamond cases with complete sampling rings")
    actual = data[field.window + "_pa"]
    x, y = data["i"] + 0.5, data["j"] + 0.5
    fitted = field.sample(x / n, y / n)
    x = x - (0.75 + shift) * n
    d = loads["two"]
    result = dict(
        direct_n=d["direct_n"],
        reconstructed_n=d["solver_n"],
        fitted_reconstructed_n=d["fitted_n"],
    )
    for outer in (3, 4):
        row = {}
        for source, p in (("solver", actual), ("fitted", fitted)):
            tips = [
                _fit(x, sign * (y - n / 2) - n * prism_flux._R, p, outer, 2)
                for sign in (-1, 1)
            ]
            row[source] = dict(cells=sum(tip["cells"] for tip in tips))
            for name in ("linear", "modes"):
                value = sum(tip[name]["force_per_h"] for tip in tips) / n
                row[source][name] = dict(
                    force_n=value,
                    error_n=value - d["direct_n"],
                    max_condition=max(tip[name]["condition"] for tip in tips),
                    max_rms_pa=max(tip[name]["rms_pa"] for tip in tips),
                )
        result[f"ring{outer}"] = row
    return result
