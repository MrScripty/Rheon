"""Check steady SST-2003m half-channel balances and compare with LM180.

Use python3 -B -S tools/channel_sst.py OUT DNS HISTORIES...
Open OUT/index.html offline or inspect summary.csv and profiles.csv.
The nominal friction speed, density and half-height are all one. Keep this
scale for the DNS comparison, including when the predicted wall load differs.
Cell U and k use slab-averaged DNS. Model shear uses -uv at the lower face.
"""

import argparse
import csv
import json
import math
from pathlib import Path
from statistics import fmean
import sys

from channel_dns import Reference, load
from channel_report import table
from channel_sampling import slab


_CASE = "n re_tau bulk amplitude iterations residual wall_pa".split()
_HEADER = (
    _CASE
    + (
        "j y u k omega nu_t f1 f2 k_production k_destruction omega_production "
        "omega_destruction cross_diffusion k_diffusivity omega_diffusivity"
    ).split()
)
_SOLVER_TOL = 1e-10
_BUDGET_TOL = 1e-8


def _require(condition, message):
    if not condition:
        raise ValueError(message)


def read(path):
    """Read one complete uniform mesh, with repeated case fields on each row."""
    rows = []
    with Path(path).open(newline="", encoding="utf8") as stream:
        reader = csv.reader(stream, strict=True)
        _require(next(reader, None) == _HEADER, "Unexpected SST header")
        for j, fields in enumerate(reader):
            row = {
                key: int(s) if key in ("n", "iterations", "j") else float(s)
                for key, s in zip(_HEADER, fields, strict=True)
            }
            _require(all(map(math.isfinite, row.values())), "Nonfinite SST data")
            n = row["n"]
            if not rows:
                _require(
                    8 <= n <= 1024
                    and 0 < row["iterations"] <= 4000
                    and 0 <= row["residual"] <= _SOLVER_TOL
                    and row["amplitude"] >= sys.float_info.min
                    and row["wall_pa"] > 0
                    and math.isclose(row["bulk"], Reference.bulk_plus, rel_tol=1e-13)
                    and math.isclose(row["re_tau"], Reference.re_tau, rel_tol=1e-13),
                    "Invalid or unconverged LM180 SST case",
                )
            _require(
                j < n
                and row["j"] == j
                and math.isclose(row["y"], (j + 0.5) / n, rel_tol=1e-13)
                and (not rows or all(row[key] == rows[0][key] for key in _CASE)),
                f"Inconsistent case metadata or coordinates at j={j}",
            )
            _require(
                row["u"] > (rows[-1]["u"] if rows else 0)
                and min(row["k"], row["omega"], row["nu_t"]) > 0
                and 0 <= row["f1"] <= 1
                and 0 <= row["f2"] <= 1
                and min(row["k_production"], row["omega_production"]) >= 0
                and min(row["k_destruction"], row["omega_destruction"]) > 0
                and min(row["k_diffusivity"], row["omega_diffusivity"])
                >= 1 / row["re_tau"],
                f"Nonphysical SST value at j={j}",
            )
            rows.append(row)
    _require(rows and len(rows) == rows[0]["n"], "Incomplete SST half-channel")
    _require(
        math.isclose(fmean(r["u"] for r in rows), rows[0]["bulk"], rel_tol=_SOLVER_TOL),
        "Inconsistent bulk speed",
    )
    return rows


def _closure(k, omega, y, nu, du, dk, dw):
    """Steady incompressible plane shear, unit density, S = |dU/dy|.

    Turbulence Modeling Resource, SST-2003m including the omega erratum
    https://tmbwg.github.io/turbmodels/sst.html
    """
    viscous = 500 * nu / (y * y * omega)
    turbulent = math.sqrt(k) / (0.09 * omega * y)
    cross = 2 * 0.856 * dk * dw / omega
    limit = 4 * 0.856 * k / (max(cross, 1e-10) * y * y)
    f1 = math.tanh(min(max(turbulent, viscous), limit) ** 4)
    f2 = math.tanh(max(2 * turbulent, viscous) ** 2)

    def blend(inner, outer):
        return f1 * inner + (1 - f1) * outer

    eddy = 0.31 * k / max(0.31 * omega, abs(du) * f2)
    loss = 0.09 * k * omega
    production = min(eddy * du * du, 10 * loss)
    return dict(
        nu_t=eddy,
        f1=f1,
        f2=f2,
        k_production=production,
        k_destruction=loss,
        omega_production=blend(5 / 9, 0.44) * production / eddy,
        omega_destruction=blend(0.075, 0.0828) * omega * omega,
        cross_diffusion=(1 - f1) * cross,
        k_diffusivity=nu + blend(0.85, 1) * eddy,
        omega_diffusivity=nu + blend(0.5, 0.856) * eddy,
    )


def _faces(values, diffusivity, wall, nu, h):
    """Positive gradients point inward, from the wall towards symmetry."""
    gradient = [2 * (values[0] - wall) / h]
    flux = [nu * gradient[0]]
    for j in range(1, len(values)):
        gradient.append((values[j] - values[j - 1]) / h)
        flux.append(0.5 * (diffusivity[j - 1] + diffusivity[j]) * gradient[j])
    return gradient + [0.0], flux + [0.0]


def _balance(flux, j, h, production, destruction=0.0, cross=0.0):
    defect = flux[j + 1] - flux[j] + h * (production - destruction + cross)
    scale = (
        abs(flux[j + 1]) + abs(flux[j]) + h * (production + destruction + abs(cross))
    )
    if not math.isfinite(defect) or not math.isfinite(scale):
        raise ValueError("Nonfinite balance")
    if scale == 0:
        _require(defect == 0, "Nonzero balance with zero scale")
        return 0.0
    return abs(defect) / scale


def _relative(rows, key, reference):
    # Equal cell widths cancel between the two RMS norms. The centre face
    # contributes zero to both norms of the shear comparison by symmetry.
    norm = math.hypot(*(r[reference] for r in rows))
    error = math.hypot(*(r[key] - r[reference] for r in rows))
    return 100 * error / norm if norm else None


def analyse(rows, dns):
    """Check the native finite-volume equations before comparing profiles."""
    s = {key: rows[0][key] for key in _CASE}
    n, wall = s["n"], s["wall_pa"]
    nu, h = 1 / s["re_tau"], 1 / n
    wall_omega = 60 * nu / (0.075 * (h / 2) ** 2)
    du, stress = _faces(
        [r["u"] for r in rows], [nu + r["nu_t"] for r in rows], 0, nu, h
    )
    dk, k_flux = _faces(
        [r["k"] for r in rows], [r["k_diffusivity"] for r in rows], 0, nu, h
    )
    dw, w_flux = _faces(
        [r["omega"] for r in rows],
        [r["omega_diffusivity"] for r in rows],
        wall_omega,
        nu,
        h,
    )
    profiles = []
    for j, r in enumerate(rows):
        slopes = [0.5 * (g[j] + g[j + 1]) for g in (du, dk, dw)]
        expected = _closure(r["k"], r["omega"], r["y"], nu, *slopes)
        for key, value in expected.items():
            _require(
                math.isclose(
                    r[key],
                    value,
                    rel_tol=1e-10,
                    abs_tol=1e-13 if key == "cross_diffusion" else 0,
                ),
                f"Inconsistent {key} at j={j}",
            )
        face_y = j / n
        mean, _ = slab(dns, face_y, (j + 1) / n)
        eddy = 0.5 * (rows[j - 1]["nu_t"] + r["nu_t"]) if j else 0.0
        profiles.append(
            dict(
                **r,
                y_plus=r["y"] / nu,
                face_y=face_y,
                face_y_plus=face_y / nu,
                slab_u=mean.u,
                slab_k=0.5 * (mean.uu + mean.vv + mean.ww),
                molecular_pa=nu * du[j],
                modeled_pa=eddy * du[j],
                ref_modeled_pa=-dns.at(face_y).uv,
                total_pa=stress[j],
                stress_error_pa=stress[j] - wall * (1 - face_y),
                momentum_residual=_balance(stress, j, h, wall),
                k_residual=_balance(
                    k_flux, j, h, r["k_production"], r["k_destruction"]
                ),
                omega_residual=_balance(
                    w_flux,
                    j,
                    h,
                    r["omega_production"],
                    r["omega_destruction"],
                    r["cross_diffusion"],
                ),
            )
        )

    errors = ("momentum_residual", "k_residual", "omega_residual")
    for key in errors:
        s[key] = max(p[key] for p in profiles)
        _require(s[key] <= _SOLVER_TOL + 1e-13, f"Excessive {key}")
    s["bulk_residual"] = abs(fmean(r["u"] for r in rows) / s["bulk"] - 1)
    _require(
        math.isclose(
            max(s[key] for key in (*errors, "bulk_residual")),
            s["residual"],
            rel_tol=1e-5,
            abs_tol=1e-13,
        ),
        "Inconsistent reported residual",
    )
    s["stress_error_pa"] = max(abs(p["stress_error_pa"]) for p in profiles)
    _require(
        s["stress_error_pa"] <= _BUDGET_TOL * wall, "Nonlinear total shear profile"
    )
    # Integrate production and losses over the unit half-height. Positive
    # wall flux denotes energy removed from the fluid at the lower wall.
    production = fmean(r["k_production"] for r in rows)
    destruction = fmean(r["k_destruction"] for r in rows)
    error = abs(math.fsum((production, -destruction, -k_flux[0])))
    s.update(
        k_production=production,
        k_destruction=destruction,
        k_wall_flux=k_flux[0],
        k_budget_error=error,
        k_budget_relative=error / (production + destruction + k_flux[0]),
        wall_bias_pct=100 * (wall - 1),
        re_tau_actual=math.sqrt(wall) / nu,
        first_y_plus=h / (2 * nu),
        first_y_plus_actual=h * math.sqrt(wall) / (2 * nu),
        dy_plus=h / nu,
        u_relative_pct=_relative(profiles, "u", "slab_u"),
        k_relative_pct=_relative(profiles, "k", "slab_k"),
        shear_relative_pct=_relative(profiles, "modeled_pa", "ref_modeled_pa"),
    )
    _require(s["k_budget_relative"] <= _BUDGET_TOL, "Unbalanced integrated k budget")
    return s, profiles


def render(cases, profiles):
    """Embed the plotted columns for local file viewing without a server."""
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf8")
    _require(template.count("{{DATA}}") == 1, "Expected one SST report data slot")
    fields = (
        "j y_plus face_y_plus u k slab_u slab_k modeled_pa ref_modeled_pa"
    ).split()
    records = {name: dict(summary=s, samples=[]) for name, s in cases.items()}
    for p in profiles:
        records[p["case"]]["samples"].append({key: p[key] for key in fields})
    data = json.dumps(list(records.values()), allow_nan=False, separators=(",", ":"))
    return template.replace("{{DATA}}", data.replace("<", r"\u003c"))


def report(paths, dns, out):
    cases, profiles = {}, []
    outputs = {
        (out / file).resolve() for file in ("summary.csv", "profiles.csv", "index.html")
    }
    for path in paths:
        _require(path.resolve() not in outputs, "SST output would overwrite an input")
        name = path.stem
        _require(
            name and name[0].isalnum() and name not in cases,
            "Invalid or duplicate SST case name",
        )
        try:
            summary, rows = analyse(read(path), dns)
        except (ArithmeticError, ValueError, csv.Error) as exc:
            raise ValueError(f"{path}: {exc}") from exc
        cases[name] = dict(case=name, **summary)
        profiles.extend(dict(case=name, **r) for r in rows)
    _require(cases, "Missing SST histories")
    page = render(cases, profiles)
    out.mkdir(parents=True, exist_ok=True)
    table(out / "summary.csv", list(cases.values()))
    table(out / "profiles.csv", profiles)
    (out / "index.html").write_text(page, encoding="utf8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("dns", type=Path)
    parser.add_argument("histories", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        report(args.histories, load(args.dns), args.out)
    except (ArithmeticError, csv.Error, OSError, ValueError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
