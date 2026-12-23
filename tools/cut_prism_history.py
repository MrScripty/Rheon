"""Check time histories for periodic cut prisms and compare matching wall areas.

Usage: python3 -S tools/cut_prism_history.py REFERENCE.csv PRODUCTION.csv
"""

import argparse
import csv
import json
import math
from pathlib import Path

import prism_history as history

BANDS = [f"{key}{j}_n" for j in range(8) for key in "ps"]
REFERENCE = ["shape", *history.REFERENCE, *BANDS]
PRODUCTION = [*history.PRODUCTION, "shape", "min_wet_fraction", *BANDS]
AREA = 0.125  # Each band combines two reflected patches of area 1/16 m².


def minimum_wet_fraction(shape, n, shift):
    """Independent exact area calculation, in units of a cell.

    The mesh is symmetric about an integer Y plane. In the upper half
    with X folded at the centre of the diamond, the solid fills x+y ≤ r.
    Integrate min(1,max(0,r-y-x)) on each folded unit cell.
    """
    if shape not in ("square", "diamond"):
        raise ValueError("Invalid cross section")
    center = 0.75 * n + shift
    r = n / 8 if shape == "square" else math.sqrt(2) * n / 8
    if not r + 2 <= center <= 2 * n - r - 2:
        raise ValueError("Invalid clearance at the opening")
    if shape == "square":
        phase = shift % 1
        return 1.0 if phase == 0.0 else min(phase, 1 - phase)

    def primitive(t):
        if t < 0:
            return 0.0
        return t * t / 2 if t < 1 else t - 0.5

    minimum = 1.0
    for i in range(math.floor(center - r), math.ceil(center + r)):
        a, b = i - center, i + 1 - center
        intervals = [(max(0.0, a), b)] if b > 0 else []
        if a < 0:
            intervals.append((max(0.0, -b), -a))
        for j in range(math.ceil(r)):
            depth = r - j
            if max(abs(a), abs(b)) <= depth - 1:
                continue
            covered = math.fsum(
                primitive(depth - x) - primitive(depth - y) for x, y in intervals
            )
            if a < 0 < b and 0 <= depth < min(-a, b):
                raise ValueError("Two disconnected fluid pockets in one cell")
            minimum = min(minimum, 1.0 - covered)
    return minimum


def _bands(rows):
    if rows[0]["shape"] not in ("square", "diamond"):
        raise ValueError("Invalid prism shape")
    for row in rows:
        for name, field in (("p", "pressure_n"), ("s", "shear_n")):
            total = math.fsum(row[f"{name}{i}_n"] for i in range(8))
            if abs(total - row[field]) > 1e-10:
                raise ValueError(f"Invalid {field} band sum at step {row['step']}")
        if row["shape"] == "square":
            if any(
                abs(row[f"s{k}_n"]) > 1e-12 or abs(row[f"p{k + 4}_n"]) > 1e-12
                for k in range(4)
            ):
                raise ValueError("Spurious X force on an aligned face")
    return rows


def reference(path):
    return _bands(history._check_reference(history._read(path, REFERENCE, 4, 8192)))


def production(path):
    data = history._read(path, PRODUCTION, 2, 65536)
    first = data[0]
    if first["n"] not in range(8, 129, 8):
        raise ValueError("Invalid resolution")
    wet = first["min_wet_fraction"]
    expected = minimum_wet_fraction(first["shape"], first["n"], first["shift_x_cells"])
    if not (0 < wet <= 1 and math.isclose(wet, expected, abs_tol=1e-11, rel_tol=1e-11)):
        raise ValueError("Invalid minimum wet fraction")
    wall_schemes = (
        "donor-aperture",
        "centered-aperture",
        "donor-corner",
        "centered-corner",
        "donor-wedge",
        "centered-wedge",
    )
    return _bands(history._check_production(data, extra_schemes=wall_schemes))


def _band_errors(rows, key):
    # Report the signed X tractions on each reflected band. Normalize
    # over all intervals and all bands together to allow exact zero bands.
    names = [f"{key}{i}_n" for i in range(8)]
    means = [history._mean([r[name] for r in rows]) / AREA for name in names]
    targets = [
        history._mean([r["reference_" + name] for r in rows]) / AREA for name in names
    ]
    error = [r[name] - r["reference_" + name] for r in rows for name in names]
    ref = [r["reference_" + name] for r in rows for name in names]
    return dict(
        mean_pa=means,
        reference_mean_pa=targets,
        mean_error_pa=[x - y for x, y in zip(means, targets, strict=True)],
        rms_error_pa=math.hypot(*error) / (AREA * math.sqrt(len(error))),
        rms_error_pct=history._percent(math.hypot(*error), math.hypot(*ref)),
    )


def compare(reference_path, production_path):
    ref = reference(reference_path)
    data = production(production_path)
    if ref[0]["shape"] != data[0]["shape"]:
        raise ValueError("Prism shapes differ")
    result = history._compare(ref, data, BANDS)
    result.update(shape=ref[0]["shape"], min_wet_fraction=data[0]["min_wet_fraction"])
    mid = len(data) // 2
    for window, rows in (("ramp", data[:mid]), ("hold", data[mid:])):
        result[window + "_bands"] = {
            "pressure": _band_errors(rows, "p"),
            "shear": _band_errors(rows, "s"),
        }
        result[window + "_terms_n"] = {
            k: history._mean([r[k] for r in rows])
            for k in ("normal_n", "constrained_shear_n", "dual_blocked_n")
        }
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("production", type=Path)
    args = parser.parse_args()
    try:
        result = compare(args.reference, args.production)
        print(json.dumps(result, indent=2, allow_nan=False))
    except (OSError, ArithmeticError, ValueError, csv.Error) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
