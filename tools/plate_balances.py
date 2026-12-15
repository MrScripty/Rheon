"""Check accepted steps of voxel_sst_developing and integrate each half second.

Scalar transfers are volume means, backflow is a volume and X impulses are
signed N s. Fractions use the magnitude of the interval wall impulse.
"""

import csv
from math import fsum, isfinite
from pathlib import Path


CONFIG = "nx ny height length re_l dt_max samples mode k_scale omega_scale".split()
LAYERS = "j u v_high k_initial omega_initial k_in omega_in".split()
OUTSIDE = {"k": 1e-8, "omega": 10.0}
SPAN = 0.04
WORK = "backflow work molecular uncapped".split()
TRANSFERS = "in out wall gain sink cross".split()
IMPULSES = "change transport dual pressure normal shear constrained".split()
STEPS = (
    "step time dt attempts div_max courant".split()
    + WORK
    + [f"{q}_{s}" for q in OUTSIDE for s in ("before", "after", *TRANSFERS, "defect")]
    + IMPULSES
    + ["residual", "closure"]
)


def rows(path, names):
    """Yield typed, finite rows from a plate CSV with this exact header."""
    names = list(names)
    integers = {"nx", "ny", "samples", "i", "j", "step", "attempts"}
    try:
        with path.open(newline="") as f:
            reader = csv.reader(f, strict=True)
            if next(reader, None) != names:
                raise ValueError("wrong header")
            for values in reader:
                row = {}
                for key, value in zip(names, values, strict=True):
                    if key == "mode":
                        row[key] = value
                    elif key in integers:
                        row[key] = int(value)
                    else:
                        row[key] = float(value)
                        if not isfinite(row[key]):
                            raise ValueError(f"nonfinite {key}")
                yield row
    except OSError as err:
        raise ValueError(str(err)) from err
    except (ValueError, csv.Error) as err:
        raise ValueError(f"{path}:{reader.line_num}: {err}") from err


def inlet(directory: Path):
    """Read the repeated case metadata and the ordered Y layers once each."""
    config, layers = {}, []
    for j, row in enumerate(rows(directory / "inlet.csv", CONFIG + LAYERS)):
        case = {k: row.pop(k) for k in CONFIG}
        if j == 0:
            config = case
            if (
                not all(4 <= case[k] <= 256 for k in ("nx", "ny"))
                or any(case[k] <= 0 for k in CONFIG if k != "mode")
                or case["mode"]
                not in ("profile", "normal", "flat", "flush", "donor", "limited")
                or (
                    case["mode"] == "flat"
                    and (case["k_scale"], case["omega_scale"]) != (1, 1)
                )
            ):
                raise ValueError(f"{directory}: invalid case")
        if (
            case != config
            or j != row["j"]
            or min(row["u"], row["omega_initial"], row["omega_in"]) <= 0
            or min(row["k_initial"], row["k_in"]) < 0
        ):
            raise ValueError(f"{directory}: invalid layer {j}")
        layers.append(row)
    if not layers or len(layers) != config["ny"]:
        raise ValueError(f"{directory}: incomplete inlet")
    return config, layers


def _check(row, key, expected, scale=0.0):
    if not isfinite(expected) or abs(row[key] - expected) > 1e-12 * max(
        scale, abs(expected)
    ):
        raise ValueError(f"step {row['step']}: inconsistent {key}")


def _balances(r):
    result = {"step": r["step"]}
    for q in OUTSIDE:
        result[q + "_residual"] = fsum(
            (
                r[q + "_after"],
                -r[q + "_before"],
                -r[q + "_gain"],
                r[q + "_sink"],
                -r[q + "_cross"],
                -r[q + "_wall"],
                -r[q + "_in"],
                r[q + "_out"],
            )
        )
        _check(result, q + "_residual", 0, max(r[q + "_before"], r[q + "_after"]))
    result["work_residual"] = fsum((r["work"], -r["molecular"], -r["uncapped"]))
    _check(result, "work_residual", 0, r["work"])
    common = (r["change"], -r["pressure"], -r["normal"], -r["shear"])
    # The discrete X balance uses dual fluxes and excludes shear acting on
    # the prescribed inlet face. Keep the physical residual separate.
    result["residual"] = fsum((*common, -r["transport"]))
    result["closure"] = fsum((*common, -r["dual"], r["constrained"]))
    return result


def _verify(r, before, rates, volume):
    if (
        min(r[k] for k in WORK) < 0
        or r["k_wall"] > 0
        or r["k_cross"] != 0
        or r["k_gain"] > r["uncapped"] * (1 + 1e-12)
        or min(r["omega_before"], r["omega_after"]) <= 0
    ):
        raise ValueError(f"step {r['step']}: invalid sources or work")
    balance = _balances(r)
    magnitudes = ("before", "after", "gain", "sink", "in", "out", "defect")
    for q, outside in OUTSIDE.items():
        if any(r[q + "_" + s] < 0 for s in magnitudes):
            raise ValueError(f"step {r['step']}: negative {q} magnitude")
        _check(r, q + "_before", before[q])
        before[q] = r[q + "_after"]
        incoming = r["dt"] * rates[q] + r["backflow"] / volume * outside
        _check(r, q + "_in", incoming)
        r[q + "_in_expected"] = incoming
        scale = max(r[q + "_before"], r[q + "_after"])
        _check(r, q + "_defect", abs(balance[q + "_residual"]), scale)
    _check(r, "constrained", rates["constrained"] * r["dt"])
    scale = max(abs(r[k]) for k in IMPULSES)
    for key in ("residual", "closure"):
        _check(r, key, balance[key], scale)
    # The momentum change subtracts two whole-domain momenta at U ~ 1.
    if abs(balance["closure"]) > 1e-13 * volume + 1e-12 * scale:
        raise ValueError(f"step {r['step']}: X momentum does not close")


def _interval(case, steps):
    def total(k):
        return fsum(r[k] for r in steps)

    out = dict(
        case,
        step=steps[-1]["step"],
        time=steps[-1]["time"],
        interval_steps=len(steps),
        retries=sum(r["attempts"] - 1 for r in steps),
        dt_min=min(r["dt"] for r in steps),
        dt_peak=max(r["dt"] for r in steps),
        div_max=max(r["div_max"] for r in steps),
        courant=max(r["courant"] for r in steps),
    )
    out.update({k: total(k) for k in WORK + IMPULSES})
    for q in OUTSIDE:
        out[q + "_before"] = steps[0][q + "_before"]
        out[q + "_after"] = steps[-1][q + "_after"]
        for s in (*TRANSFERS, "in_expected"):
            key = q + "_" + s
            out[key] = total(key)
        out[q + "_defect"] = max(r[q + "_defect"] for r in steps)
    out.update(_balances(out))
    shear = abs(out["shear"])
    if not shear:
        raise ValueError(f"step {out['step']}: zero net wall impulse")
    out.update(
        residual_fraction=out["residual"] / shear,
        constrained_fraction=abs(out["constrained"]) / shear,
        closure_fraction=out["closure"] / shear,
        dual_shift_fraction=(out["dual"] - out["transport"]) / shear,
    )
    return out


def read(directory: Path, expected_samples=None):
    """Return one audit per complete 0.5 s interval, rejecting partial runs."""
    case, layers = inlet(directory)
    if expected_samples is not None and expected_samples != case["samples"]:
        raise ValueError(f"{directory}: unexpected sample count")
    case["case"] = directory.name
    length, height, ny = case["length"], case["height"], case["ny"]
    volume = length * height * SPAN
    if not isfinite(volume) or volume <= 0 or height / ny == 0:
        raise ValueError(f"{directory}: invalid domain volume or layer height")
    before = {q: fsum(y[q + "_initial"] for y in layers) / ny for q in OUTSIDE}
    rates = {
        q: fsum(y["u"] * y[q + "_in"] for y in layers) / ny / length for q in OUTSIDE
    }
    # The inlet half-cell has prescribed speed and a no-slip wall at dy/2.
    rates["constrained"] = (
        -layers[0]["u"] * SPAN * (length / case["nx"]) / (height / ny) / case["re_l"]
    )
    results, steps, time = [], [], 0.0
    for index, r in enumerate(rows(directory / "steps.csv", STEPS), 1):
        end = 0.5 * (len(results) + 1)
        if (
            r["step"] != index
            or r["time"] != time + r["dt"]
            or not time < r["time"] <= end
            or not 0 < r["dt"] <= case["dt_max"]
            or not 1 <= r["attempts"] <= 8
            or not 0 <= r["div_max"] <= 1e-7
            or not 0 <= r["courant"] <= 0.95
        ):
            raise ValueError(f"{directory}: invalid clock or limits at step {index}")
        _verify(r, before, rates, volume)
        steps.append(r)
        time = r["time"]
        if time == end:
            results.append(_interval(case, steps))
            steps.clear()
    if steps or len(results) != case["samples"]:
        raise ValueError(f"{directory}: wrong length or incomplete interval")
    return results
