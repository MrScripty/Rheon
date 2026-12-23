"""Render one or more complete pairs from graded_coupled_compare.compare."""

from base64 import b64encode
from hashlib import sha256
import json
from pathlib import Path

import backstep_growth as growth
import backstep_reference
from graded_coupled_regions import SEGMENTS
from graded_growth_report import number
import graded_growth_study as study

LAWS = ("linear", "qcr2000")
WINDOWS = ((0, 40), (40, 80), (80, 120))
SUMMARY = (
    "reattachment",
    "growth_u_rmse",
    "growth_v_rmse",
    "growth_shear_rmse_pa",
    "bottom_cp_rms",
    "top_cp_rms",
)
ERRORS = ("u_rmse", "v_rmse", "shear_rmse_pa")
MEASUREMENT = ("measured_u", "measured_v", "measured_shear_pa")
PREDICTION = ("u", "v", "modeled_pa")
MOMENTUM = (
    "pressure_pa",
    "advective_pa",
    "normal_pa",
    "top_advection_pa",
    "top_modeled_pa",
    "top_molecular_pa",
    "wall_pa",
    "storage_pa",
)


def label(run):
    settings = [
        run.mode.capitalize(),
        f"{run.x} cells/H",
        f"{run.height} + 64 layers",
        "Half step" if run.half else "Full step",
    ]
    if run.nz > 1:
        settings.append(f"{run.nz} planes")
    if run.seed:
        settings.append(f"{run.seed / 100} m/s seed")
    if run.amplitude:
        settings.append(f"{run.amplitude}% mode")
    if run.vortex_hz is not None:
        settings.append(f"{run.vortex_hz:g} Hz vortex")
    return " · ".join(settings)


def window_key(row, runs):
    name = row.get("case")
    if not isinstance(name, str) or name not in runs:
        raise ValueError("Unexpected case")
    run = runs[name]
    if (
        row.get("mode") != run.mode
        or number(row, "x_per_h") != run.x
        or number(row, "height") != run.height
        or number(row, "nz") != run.nz
        or row.get("clock_sha256") != study.clock_digest(run.half)
    ):
        raise ValueError(f"Unexpected settings or clock for {name}")
    return name, number(row, "start_s"), number(row, "end_s")


def index(rows, dimensions, runs):
    result = {}
    for row in rows:
        law = row.get("law")
        if law not in LAWS:
            raise ValueError("Unexpected case or stress law")
        key = window_key(row, runs)
        key += tuple(number(row, k) for k in dimensions)
        if law in result.setdefault(key, {}):
            raise ValueError(f"Duplicate {law} data at {key}")
        result[key][law] = row
    return result


def regional_windows(rows, runs):
    """Keep each paired difference at its actual face height, including the union."""
    grouped = {}
    for row in rows:
        key = window_key(row, runs)
        if runs[key[0]].nz != 1:
            raise ValueError(f"Unexpected multi-plane region at {key}")
        y = number(row, "y")
        segment = number(row, "x0"), number(row, "x1")
        parts = grouped.setdefault(key, {}).setdefault(y, {})
        if segment in parts:
            raise ValueError(f"Duplicate region at {key}, {y}, {segment}")
        parts[segment] = dict(
            x0=segment[0],
            x1=segment[1],
            **{k: number(row, f"delta_{k}") for k in MOMENTUM},
        )
    for key, levels in grouped.items():
        for y, parts in levels.items():
            if set(parts) != set(SEGMENTS):
                raise ValueError(f"Incomplete regional comparison at {key}, {y}")
    return grouped


def take(table, key, fields):
    pair = table.pop(key, {})
    if set(pair) != set(LAWS):
        raise ValueError(f"Incomplete stress comparison at {key}")
    return {
        law: {k: number(pair[law], k, missing=k == "reattachment") for k in fields}
        for law in LAWS
    }


def collect(summaries, stations, points, regional=()):
    """Join by physical coordinate. Supply one shared measurement per knot."""
    runs = {run.name: run for run in study.scenarios()}
    totals = index(summaries, (), runs)
    scores = index(stations, ("x",), runs)
    samples = index(points, ("x", "y"), runs)
    budgets = regional_windows(regional, runs)
    names = {key[0] for key in totals}
    if not names:
        raise ValueError("No coupled cases to display")
    observed = {}
    cases = []
    for name in sorted(names):
        windows = []
        levels = None
        for start, end in WINDOWS:
            key = name, start, end
            summary = take(totals, key, SUMMARY)
            sections = []
            for x in growth.STATIONS:
                position = (*key, x)
                errors = take(scores, position, ERRORS)
                profile = []
                for y in growth.UPPER if x == 0 else growth.HEIGHTS:
                    pair = take(samples, (*position, y), MEASUREMENT + PREDICTION)
                    for values in pair.values():
                        measured = {
                            k: values.pop(m) for k, m in zip(PREDICTION, MEASUREMENT)
                        }
                        if observed.setdefault((x, y), measured) != measured:
                            raise ValueError(f"Conflicting measurements at {(x, y)}")
                    profile.append(dict(y=y, measured=measured, **pair))
                sections.append(dict(x=x, errors=errors, points=profile))
            window = dict(start=start, end=end, summary=summary, stations=sections)
            heights = budgets.pop(key, {})
            if levels is not None and levels != heights.keys():
                raise ValueError(f"Inconsistent regional heights at {key}")
            levels = heights.keys()
            if heights:
                window["regions"] = [
                    dict(y=y, segments=[heights[y][s] for s in SEGMENTS])
                    for y in sorted(heights)
                ]
            windows.append(window)
        cases.append(dict(case=name, label=label(runs[name]), windows=windows))
    if totals or scores or samples:
        raise ValueError("Unexpected window, station or profile location")
    if budgets:
        raise ValueError("Unexpected regional case or window")
    return dict(
        cases=cases,
        measured=backstep_reference.REATTACHMENT,
        uncertainty=backstep_reference.REATTACHMENT_ERROR,
    )


def render(summaries, stations, points, regional=()):
    """Return a self-contained HTML comparison without writing files."""
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
    data = json.dumps(
        collect(summaries, stations, points, regional),
        allow_nan=False,
        separators=(",", ":"),
    )
    safe = data.replace("&", r"\u0026").replace("<", r"\u003c").replace(">", r"\u003e")
    script = template.split("<script>", 1)[1].split("</script>", 1)[0]
    digest = b64encode(sha256(script.encode("utf-8")).digest()).decode("ascii")
    return template.replace("__SCRIPT_HASH__", digest).replace("__COUPLED_DATA__", safe)
