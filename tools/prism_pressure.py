"""Separate pressure sampling and field errors on a fixed periodic prism.

Generate the solver CSVs with voxel_cut_prism --fields NEW.csv, then pass
that file and the corresponding force history here. Supply the same driver
for evaluating the pressure functionals on prescribed samples.
"""

import argparse
import csv
import io
import json
import math
from pathlib import Path
from statistics import fmean
import subprocess

import numpy as np

import cut_prism_history
import prism_field
import prism_flux


_WINDOWS = ("ramp", "hold")
_METHODS = ("cell", "linear", "quadratic", "applied")
_FIELDS = (
    "shape,n,shift_x_cells,steps,i,j,wet,ax,ay,ramp_pa,ramp_u,ramp_v,"
    "hold_pa,hold_u,hold_v"
)
_PATCHES = (
    "i,j,x_m,y_m,sx_m2,sy_m2,quadratic_area_m2,cell_n,linear_n,"
    "quadratic_n,applied_n,b0,b1,b2,b3,b4,b5,b6,b7"
)


def _close(a, b, what):
    if not np.allclose(a, b, atol=2e-11, rtol=2e-11):
        raise ValueError("Inconsistent " + what)


def _read(path, history):
    run = history[0]
    n = run["n"]
    with Path(path).open() as f:
        if f.readline().rstrip() != _FIELDS:
            raise ValueError("Unexpected field header")
        rows = np.loadtxt(
            f, delimiter=",", dtype=str, comments=None, max_rows=2 * n * n + 1
        )
    if rows.shape != (2 * n * n, len(_FIELDS.split(","))) or np.any(
        rows[:, 0] != run["shape"]
    ):
        raise ValueError("Field size or shape mismatch")
    values = rows[:, 1:].astype(float)
    if not np.all(np.isfinite(values)):
        raise ValueError("Nonfinite field")
    data = dict(
        zip(_FIELDS.split(",")[1:], values.T.reshape(-1, n, 2 * n), strict=True)
    )
    for key in ("n", "shift_x_cells", "steps"):
        if np.any(data[key] != run[key]):
            raise ValueError("Field settings do not match history")
    j, i = np.indices((n, 2 * n))
    if np.any(i != data["i"]) or np.any(j != data["j"]):
        raise ValueError("Reordered or missing cells")
    wet = data["wet"]
    for fraction in (wet, data["ax"], data["ay"]):
        if fraction.min() < 0 or fraction.max() > 1:
            raise ValueError("Invalid volume or aperture fraction")
    _close(wet.sum() / n**2, 2 - 0.25**2, "wet volume")
    _close(wet[wet > 0].min(), run["min_wet_fraction"], "smallest cut cell")
    for window, speed in zip(_WINDOWS, (0.125, 0.25), strict=True):
        _close(data[window + "_u"][:, 0], speed, "prescribed inlet")
        ux = data["ax"] * data[window + "_u"]
        vy = data["ay"] * data[window + "_v"]
        section = ux.sum(axis=0) / n
        if np.max(np.abs(section - speed)) > 1e-7:
            raise ValueError("Unexpected section flux")
        # The outlet face itself is absent from the low-face arrays. The
        # upper Y wall is impermeable. Normalize only by the full cell
        # volume so tiny cut cells do not amplify summation roundoff.
        divergence = np.diff(ux, axis=1) + np.diff(vy, axis=0, append=0.0)[:, :-1]
        if np.any(vy[0] != 0) or n * np.max(np.abs(divergence)) > 1.01e-7:
            raise ValueError("Unbalanced mean flux")
    return data


def _probe(driver, run, pressure):
    command = [
        str(driver),
        "--pressure",
        str(run["n"]),
        run["shape"],
        str(run["shift_x_cells"]),
    ]
    result = subprocess.run(
        command,
        input=" ".join(map(str, pressure.ravel())),
        text=True,
        stdout=subprocess.PIPE,
        check=True,
    )
    stream = io.StringIO(result.stdout)
    if stream.readline().rstrip() != _PATCHES:
        raise ValueError("Unexpected patch header")
    rows = np.loadtxt(stream, delimiter=",", comments=None, ndmin=2)
    if not np.isfinite(rows).all() or rows.shape[1] != len(_PATCHES.split(",")):
        raise ValueError("Invalid patch result")
    areas = np.hypot(rows[:, 4], rows[:, 5])
    shares = rows[:, 11:]
    if (shares < 0).any() or (shares > 1).any() or np.any(areas <= 0):
        raise ValueError("Invalid patch areas or shares")
    _close(shares.sum(axis=1), 1.0, "patch allocation")
    _close(areas @ shares, 0.125, "wall sections")
    _close(rows[:, 4:6].sum(axis=0), 0.0, "oriented areas")
    return rows


def _forces(driver, run, field, data, history):
    window = field.window
    x = (data["i"] + 0.5) / run["n"]
    y = (data["j"] + 0.5) / run["n"]
    inside = field.inside(x, y)
    actual = data[window + "_pa"]
    clipped = field.sample(x, y)
    matrices = {}
    patches = None
    # Changing just the buried centres isolates their influence, including
    # any slopes on adjacent patches. These are linear operations in p.
    for name, samples in (
        ("solver", actual),
        ("constant", clipped),
        ("mirror", field.sample(x, y, "mirror")),
        ("outside", np.where(inside, 0.0, actual - clipped)),
    ):
        b = _probe(driver, run, samples)
        if patches is None:
            patches = b
        elif not (
            np.array_equal(patches[:, :7], b[:, :7])
            and np.array_equal(patches[:, 11:], b[:, 11:])
        ):
            raise ValueError("Pressure-dependent patch geometry")
        matrices[name] = b[:, 7:11].T @ b[:, 11:]
    p = patches
    linear = matrices["solver"][1]
    _close(
        linear,
        [fmean(r[f"p{i}_n"] for r in history) for i in range(8)],
        "wall pressure history",
    )
    _close(linear.sum(), fmean(r["pressure_n"] for r in history), "surface integral")
    _close(
        matrices["solver"][3].sum(),
        fmean(r["applied_pressure_n"] for r in history),
        "pressure reaction",
    )
    trace = (-p[:, 4] * field.sample(p[:, 2], p[:, 3])) @ p[:, 11:]
    direct = field.bands_n
    rows = {}
    for i, method in enumerate(_METHODS):
        s, c, m, e = (
            matrices[k][i] for k in ("solver", "constant", "mirror", "outside")
        )
        values = dict(
            reference=direct,
            centroid=trace,
            solver=s,
            constant=c,
            mirror=m,
            quadrature=trace - direct,
            sampling=c - trace,
            exterior_field=e,
            interior_extension=s - c - e,
            net=s - direct,
        )
        rows[method] = {
            key: {"total_n": math.fsum(v), "bands_n": v.tolist()}
            for key, v in values.items()
        }
    return dict(
        quadratic_area_m2=float(p[:, 6].sum()),
        solid_centres=int(np.count_nonzero(inside & (data["wet"] > 0))),
        forces=rows,
    )


def compare(driver, fields_path, history_path, fitted):
    """Require the same physical placement, clock and applied reaction."""
    history = cut_prism_history.production(history_path)
    run = history[0]
    data = _read(fields_path, history)
    shift = run["shift_x_cells"] / run["n"]
    if set(fitted) != set(_WINDOWS):
        raise ValueError("Mismatched fitted windows")
    case = fitted["ramp"].case
    if case.shape != run["shape"] or abs(case.shift_m - shift) > 1e-13:
        raise ValueError("Mismatched fitted case")
    if case.steps % run["steps"]:
        raise ValueError("Mismatched fitted clock")
    results = {}
    mid = len(history) // 2
    for window, block in zip(_WINDOWS, (history[:mid], history[mid:]), strict=True):
        field = fitted[window]
        if field.case != case or field.window != window:
            raise ValueError("Mismatched fitted window")
        results[window] = _forces(driver, run, field, data, block)
        results[window]["faces"] = prism_flux.compare(
            case.shape,
            run["n"],
            shift,
            field,
            data[window + "_u"],
            data[window + "_v"],
            data["ax"],
            data["ay"],
        )
    return dict(
        backend=run["backend"],
        scheme=run["scheme"],
        n=run["n"],
        steps=run["steps"],
        shift_x_cells=run["shift_x_cells"],
        reference=case._asdict(),
        **results,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("driver", type=Path)
    parser.add_argument("fields", type=Path)
    parser.add_argument("history", type=Path)
    parser.add_argument("--cache", type=Path, help="Read existing fitted fields")
    parser.add_argument("--divisions", type=int, default=24)
    args = parser.parse_args()
    try:
        if args.cache:
            fitted = prism_field.load(args.cache)
        else:
            r = cut_prism_history.production(args.history)[0]
            fitted = prism_field.solve(
                r["shape"], args.divisions, 512, shift_m=r["shift_x_cells"] / r["n"]
            )
        result = compare(args.driver.resolve(), args.fields, args.history, fitted)
        print(json.dumps(result, allow_nan=False, indent=2))
    except (
        ArithmeticError,
        OSError,
        ValueError,
        subprocess.CalledProcessError,
        csv.Error,
    ) as e:
        parser.error(str(e))


if __name__ == "__main__":
    main()
