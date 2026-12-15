"""Check a steady layered SST half-channel and compare with Lee & Moser LM180.

The DNS scales are fixed at unit nominal friction speed, density and
half-height. Only first_y_plus_actual and re_tau_actual use the simulated
friction speed. The weighted RMS comparisons use physical cell volumes for
U and k and face dual volumes for turbulent shear. Positive scalar fluxes
point inward. Finite residuals are reported even when the equations have
not converged, so check them before interpreting the profile differences.

With --reference, compare U and k to a finer solution of the same model.
The reference supplies a common drive for the relative pressure-gradient
comparison. The wall condition for omega depends on the first layer width,
so omega has no fine-grid profile score.
"""

import argparse
import csv
from itertools import pairwise
import math
from pathlib import Path
import sys
from typing import NamedTuple

import channel_dns
from channel_sampling import slab
from channel_sst import _closure

NU = 1 / channel_dns.Reference.re_tau


class Layer(NamedTuple):
    i: int
    lo: float
    hi: float
    u: float
    k: float
    omega: float
    nu_t: float
    shear: float
    k_flux: float
    omega_flux: float
    drive: float
    bulk: float
    iterations: int
    production: str

    @property
    def h(self):
        return self.hi - self.lo


def read(path):
    rows = []
    with Path(path).open(encoding="utf8", newline="") as stream:
        records = csv.reader(stream, strict=True)
        if next(records, None) != list(Layer._fields):
            raise ValueError("Unexpected layer header")
        for i, record in enumerate(records):
            if len(record) != len(Layer._fields):
                raise ValueError(f"Malformed layer at i={i}")
            row = Layer(
                int(record[0]), *map(float, record[1:-2]), int(record[-2]), record[-1]
            )
            if not all(map(math.isfinite, row[1:-2])):
                raise ValueError(f"Nonfinite data at i={i}")
            if (
                row.i != i
                or row.lo != (rows[-1].hi if rows else 0)
                or not row.lo < row.hi <= 1
            ):
                raise ValueError(f"Invalid layer index or face at i={i}")
            if not (
                row.production in ("gradient", "matched")
                and 0 < row.iterations < 2**64
                and row.drive > 0
                and row.bulk > 0
                and (not rows or row[-4:] == rows[0][-4:])
            ):
                raise ValueError(f"Invalid or inconsistent case at i={i}")
            if (
                row.u <= (rows[-1].u if rows else 0)
                or min(row.k, row.omega, row.nu_t, row.shear) <= 0
            ):
                raise ValueError(f"Nonphysical turbulent channel at i={i}")
            rows.append(row)
    if len(rows) < 2 or rows[-1].hi != 1:
        raise ValueError("Incomplete turbulent half-channel")
    return rows


def slopes(rows, key, wall):
    """Derivatives at the lower faces, followed by symmetry at the centre."""
    result = [(getattr(rows[0], key) - wall) / (0.5 * rows[0].h)]
    for a, b in pairwise(rows):
        result.append((getattr(b, key) - getattr(a, key)) / (0.5 * (a.h + b.h)))
    return result + [0.0]


def viscosity(rows, eddy):
    """Total viscosity from two half-cell resistances in series."""
    face = [NU]
    for j, (a, b) in enumerate(pairwise(rows)):
        face.append((a.h + b.h) / (a.h / (NU + eddy[j]) + b.h / (NU + eddy[j + 1])))
    return face


def scalar_flux(rows, gradient, diffusivity):
    """Linearly interpolate diffusivity, retaining only molecular wall flux."""
    flux = [-NU * gradient[0]]
    for j, (a, b) in enumerate(pairwise(rows), 1):
        d = (b.h * diffusivity[j - 1] + a.h * diffusivity[j]) / (a.h + b.h)
        flux.append(-d * gradient[j])
    return flux


def sources(rows, du, dk, dw):
    """Recompute viscosity and scalar sources from the three state variables."""
    terms = []
    for j, r in enumerate(rows):
        gradients = [0.5 * (g[j] + g[j + 1]) for g in (du, dk, dw)]
        terms.append(_closure(r.k, r.omega, (r.lo + r.hi) / 2, NU, *gradients))
    if rows[0].production == "matched":
        # Reconstruct both neighbouring viscosities without the exported nu_t.
        face = viscosity(rows, [t["nu_t"] for t in terms])
        for j, t in enumerate(terms):
            # A shared face distributes its turbulent work among both
            # adjacent layers. The no-slip wall contributes molecular work only.
            squared = math.fsum(
                face[f] * du[f] ** 2 for f in (j, j + 1) if 0 < f < len(rows)
            )
            squared /= 2 * (NU + t["nu_t"])
            gamma = t["f1"] * (5 / 9) + (1 - t["f1"]) * 0.44
            limited = min(squared, 10 * t["k_destruction"] / t["nu_t"])
            t["k_production"] = t["nu_t"] * limited
            t["omega_production"] = gamma * limited
    return terms


def residual(*signed):
    """Net imbalance divided by the sum of absolute contributions."""
    scale = math.fsum(map(abs, signed))
    return abs(math.fsum(signed)) / scale if scale else 0.0


def relative(a, b):
    scale = max(abs(a), abs(b))
    return abs(a - b) / scale if scale else 0.0


def balances(rows, du):
    face = viscosity(rows, [r.nu_t for r in rows])
    dk = slopes(rows, "k", 0)
    wall_omega = 60 * NU / (0.075 * (rows[0].h / 2) ** 2)
    dw = slopes(rows, "omega", wall_omega)
    terms = sources(rows, du, dk, dw)
    drive = rows[0].drive
    shear = [r.shear for r in rows] + [0.0]
    result = dict(
        stress_error_pa=max(abs(r.shear - drive * (1 - r.lo)) for r in rows),
        viscosity_error_pa=max(
            abs(r.shear - face[j] * du[j]) for j, r in enumerate(rows)
        ),
        momentum_residual=max(
            residual(shear[j + 1], -shear[j], r.h * drive) for j, r in enumerate(rows)
        ),
        nu_t_residual=max(
            relative(r.nu_t, t["nu_t"]) for r, t in zip(rows, terms, strict=True)
        ),
    )
    for key, gradient in (("k", dk), ("omega", dw)):
        diffusivity = [t[key + "_diffusivity"] for t in terms]
        expected = scalar_flux(rows, gradient, diffusivity)
        flux = [getattr(r, key + "_flux") for r in rows]
        result[key + "_flux_residual"] = max(
            relative(a, b) for a, b in zip(flux, expected, strict=True)
        )
        flux.append(0.0)
        errors = []
        for j, (r, t) in enumerate(zip(rows, terms, strict=True)):
            errors.append(
                residual(
                    flux[j],
                    -flux[j + 1],
                    r.h * t[key + "_production"],
                    -r.h * t[key + "_destruction"],
                    r.h * t["cross_diffusion"] if key == "omega" else 0.0,
                )
            )
        result[key + "_residual"] = max(errors)
    production = math.fsum(
        r.h * t["k_production"] for r, t in zip(rows, terms, strict=True)
    )
    destruction = math.fsum(
        r.h * t["k_destruction"] for r, t in zip(rows, terms, strict=True)
    )
    result["k_budget_relative"] = residual(rows[0].k_flux, production, -destruction)
    return result


def errors(samples):
    """Each sequence of (width, computed, reference) spans a unit half-gap."""
    error = math.hypot(*(math.sqrt(h) * (a - b) for h, a, b in samples))
    norm = math.hypot(*(math.sqrt(h) * b for h, _, b in samples))
    return error, 100 * error / norm if norm else None


def remap(reference, target):
    """Integrate the piecewise-constant fine solution on each target slab."""
    if len(reference) <= len(target):
        raise ValueError("Reference must have more layers than the target")
    j = 0
    averages = []
    worst = 0.0
    for cell in target:
        pieces = []
        while j < len(reference) and reference[j].lo < cell.hi:
            fine = reference[j]
            width = min(fine.hi, cell.hi) - max(fine.lo, cell.lo)
            worst = max(worst, fine.h / cell.h)
            if worst > 1 + 1e-12:
                raise ValueError(f"Reference is locally coarser at i={cell.i}")
            pieces.append((width, fine))
            if fine.hi > cell.hi:
                break
            j += 1
        covered = math.fsum(w for w, _ in pieces)
        if not math.isclose(covered, cell.h, rel_tol=1e-12):
            raise ValueError(f"Incomplete reference coverage at i={cell.i}")
        averages.append(
            (
                math.fsum(w * r.u for w, r in pieces) / cell.h,
                math.fsum(w * r.k for w, r in pieces) / cell.h,
            )
        )
    return averages, worst


def compare_reference(rows, reference):
    if reference[0].production != rows[0].production:
        raise ValueError("Reference and target must use the same SST production")
    means, ratio = remap(reference, rows)
    _, u_pct = errors([(r.h, r.u, u) for r, (u, _) in zip(rows, means, strict=True)])
    _, k_pct = errors([(r.h, r.k, k) for r, (_, k) in zip(rows, means, strict=True)])
    result = dict(
        reference_n=len(reference),
        reference_drive=reference[0].drive,
        reference_wall_pa=reference[0].shear,
        drive_bias_vs_reference_pct=100 * (rows[0].drive / reference[0].drive - 1),
        wall_bias_vs_reference_pct=100 * (rows[0].shear / reference[0].shear - 1),
        u_vs_reference_pct=u_pct,
        k_vs_reference_pct=k_pct,
        max_overlap_width_ratio=ratio,
    )
    if any(v is None or not math.isfinite(v) for v in result.values()):
        raise ValueError("Invalid fine-grid comparison")
    return result


def analyse(rows, dns):
    first = rows[0]
    widths = [r.h for r in rows]
    wall = first.shear
    actual_re = math.sqrt(wall) / NU
    bulk = math.fsum(r.h * r.u for r in rows)
    du = slopes(rows, "u", 0)
    u, k, shear = [], [], []
    for j, r in enumerate(rows):
        mean, _ = slab(dns, r.lo, r.hi)
        u.append((r.h, r.u, mean.u))
        k.append((r.h, r.k, 0.5 * (mean.uu + mean.vv + mean.ww)))
        dual = (r.h + (rows[j - 1].h if j else 0)) / 2
        shear.append((dual, r.shear - NU * du[j], -dns.at(r.lo).uv))
    shear.append((rows[-1].h / 2, 0.0, -dns.at(1).uv))
    u_error, u_pct = errors(u)
    k_error, k_pct = errors(k)
    shear_error, shear_pct = errors(shear)
    result = dict(
        n=len(rows),
        iterations=first.iterations,
        production=first.production,
        first_dy=first.h,
        last_dy=rows[-1].h,
        thickness_ratio=max(widths) / min(widths),
        max_adjacent_ratio=max(max(a, b) / min(a, b) for a, b in pairwise(widths)),
        first_y_plus=first.h / (2 * NU),
        first_y_plus_actual=first.h * actual_re / 2,
        re_tau_actual=actual_re,
        drive=first.drive,
        bulk=bulk,
        wall_pa=wall,
        wall_bias_pct=100 * (wall - 1),
        u_rms=u_error,
        u_relative_pct=u_pct,
        k_rms=k_error,
        k_relative_pct=k_pct,
        shear_rms_pa=shear_error,
        shear_relative_pct=shear_pct,
        bulk_residual=abs(bulk / dns.bulk_plus - 1),
        reported_bulk_residual=abs(bulk / first.bulk - 1),
        **balances(rows, du),
    )
    if not all(
        math.isfinite(v)
        for key, v in result.items()
        if key != "production" and v is not None
    ):
        raise ValueError("Nonfinite channel comparison")
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dns", type=Path)
    parser.add_argument("runs", nargs="+", type=Path)
    parser.add_argument(
        "--reference",
        type=Path,
        action="append",
        default=[],
        metavar="RUN.csv",
        help="Finer run with the same production mode and no locally wider cells",
    )
    args = parser.parse_args(argv)
    if len(args.reference) > 1:
        parser.error("Provide a single fine-grid reference")
    reference = None
    path = args.dns
    try:
        dns = channel_dns.load(path)
        if args.reference:
            path = args.reference[0]
            reference = read(path)
        results = []
        for path in args.runs:
            rows = read(path)
            result = dict(file=path.name, **analyse(rows, dns))
            if reference is not None:
                result.update(
                    reference_file=args.reference[0].name,
                    **compare_reference(rows, reference),
                )
            results.append(result)
    except (ValueError, ArithmeticError, OSError, csv.Error) as exc:
        parser.error(f"{path}: {exc}")
    writer = csv.DictWriter(
        sys.stdout, fieldnames=results[0].keys(), lineterminator="\n"
    )
    writer.writeheader()
    writer.writerows(results)


if __name__ == "__main__":
    main()
