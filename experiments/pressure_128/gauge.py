"""Measure roundoff from storing the pressure reference in every voxel."""

import json

import numpy as np

from grid import DT, Fixture, apply, corrected_faces, divergence, interior
from interface import solve_centered


def compare(n, case):
    fixture = Fixture(n, case)
    # Keep the density profile and face weights. Replace the manufactured flow
    # with one gravity impulse from rest, excluding the sealed wall faces.
    predictor = [np.zeros_like(v) for v in fixture.predictor]
    predictor[2][interior(2)] = -9.81 * DT
    rhs = -divergence(predictor) / (DT * n**3)
    norm = np.linalg.norm(rhs)

    def measure(pressure):
        residual = rhs - apply(fixture.weights, pressure)
        velocity = corrected_faces(predictor, fixture.density, pressure)
        return {
            "relative_residual": float(np.linalg.norm(residual) / norm),
            "predicted_divergence_s_inv": float(DT * n**3 * np.max(np.abs(residual))),
            "divergence_s_inv": float(np.max(np.abs(divergence(velocity)))),
            "speed_max_m_s": max(float(np.max(np.abs(v))) for v in velocity),
        }

    pressure, first = solve_centered(fixture.density, rhs)
    # Refine once to separate solve error from rounding the reference shift.
    # Project just the roundoff-contaminated correction onto the range of L.
    # Both measurements use the original, unmodified physical RHS.
    residual = rhs - apply(fixture.weights, pressure)
    correction, second = solve_centered(fixture.density, residual - residual.mean())
    pressure += correction
    reference = float(pressure[0, 0, 0])
    return {
        "fixture": case,
        "size": n,
        "poisson_solves": first["poisson_solves"] + second["poisson_solves"],
        "reference_pa": reference,
        "separate_reference": measure(pressure),
        "shifted_voxels": measure(pressure - reference),
    }


if __name__ == "__main__":
    for profile in ("layers", "sphere", "bubble", "diffuse"):
        print(json.dumps(compare(128, profile), allow_nan=False), flush=True)
