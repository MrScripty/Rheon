"""Render one or more complete pairs from graded_coupled_compare.compare."""

from base64 import b64encode
from hashlib import sha256
import json
from pathlib import Path

import backstep_growth as growth
import backstep_reference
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


def index(rows, dimensions, runs):
    result = {}
    for row in rows:
        name, law = row.get("case"), row.get("law")
        if not isinstance(name, str) or name not in runs or law not in LAWS:
            raise ValueError("Unexpected case or stress law")
        run = runs[name]
        if (
            row.get("mode") != run.mode
            or number(row, "x_per_h") != run.x
            or number(row, "height") != run.height
            or number(row, "nz") != run.nz
            or row.get("clock_sha256") != study.clock_digest(run.half)
        ):
            raise ValueError(f"Unexpected settings or clock for {name}")
        key = (name, number(row, "start_s"), number(row, "end_s"))
        key += tuple(number(row, k) for k in dimensions)
        if law in result.setdefault(key, {}):
            raise ValueError(f"Duplicate {law} data at {key}")
        result[key][law] = row
    return result


def take(table, key, fields):
    pair = table.pop(key, {})
    if set(pair) != set(LAWS):
        raise ValueError(f"Incomplete stress comparison at {key}")
    return {
        law: {k: number(pair[law], k, missing=k == "reattachment") for k in fields}
        for law in LAWS
    }


def collect(summaries, stations, points):
    """Join by physical coordinate. Supply one shared measurement per knot."""
    runs = {run.name: run for run in study.scenarios()}
    totals = index(summaries, (), runs)
    scores = index(stations, ("x",), runs)
    samples = index(points, ("x", "y"), runs)
    names = {key[0] for key in totals}
    if not names:
        raise ValueError("No coupled cases to display")
    observed = {}
    cases = []
    for name in sorted(names):
        windows = []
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
            windows.append(
                dict(start=start, end=end, summary=summary, stations=sections)
            )
        cases.append(dict(case=name, label=label(runs[name]), windows=windows))
    if totals or scores or samples:
        raise ValueError("Unexpected window, station or profile location")
    return dict(
        cases=cases,
        measured=backstep_reference.REATTACHMENT,
        uncertainty=backstep_reference.REATTACHMENT_ERROR,
    )


def render(summaries, stations, points):
    """Return a self-contained HTML comparison without writing files."""
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
    data = json.dumps(
        collect(summaries, stations, points), allow_nan=False, separators=(",", ":")
    )
    safe = data.replace("&", r"\u0026").replace("<", r"\u003c").replace(">", r"\u003e")
    script = template.split("<script>", 1)[1].split("</script>", 1)[0]
    digest = b64encode(sha256(script.encode("utf-8")).digest()).decode("ascii")
    return template.replace("__SCRIPT_HASH__", digest).replace("__COUPLED_DATA__", safe)
