"""Render a self-contained comparison of frozen-field 2DBFS stresses."""

from base64 import b64encode
from hashlib import sha256
import json
import math
from pathlib import Path

import backstep_growth


STATIONS = backstep_growth.STATIONS[2:-1]
HEIGHTS = backstep_growth.HEIGHTS[1:-1]
MODELS = ("linear", "qcr", "holdout_linear", "holdout_qcr")
FIELDS = tuple(f"{model}_{k}" for model in ("measured", *MODELS) for k in ("n", "s"))


def _number(row, key):
    value = row.get(key)
    if type(value) not in (float, int) or not math.isfinite(value):
        raise ValueError(f"Expected finite stress comparison field {key}")
    return value


def _errors(points):
    """Pool signed component differences before normalizing by measurement norm."""
    target = math.hypot(*(p[f"measured_{k}"] for p in points for k in ("n", "s")))
    errors = {}
    for model in MODELS:
        norm = math.hypot(
            *(
                p[f"{model}_{k}"] - p[f"measured_{k}"]
                for p in points
                for k in ("n", "s")
            )
        )
        errors[model] = norm / target if target else None
    return errors


def collect(points):
    """Group complete matched profiles, retaining only fields used by the viewer."""
    cases = {}
    for row in points:
        name = row.get("case")
        if not isinstance(name, str) or not name.strip():
            raise ValueError("Expected a case name")
        start, end = row.get("start_s"), row.get("end_s")
        if type(start) is not int or type(end) is not int or not 0 <= start < end:
            raise ValueError(f"Invalid time window for {name}")
        x, y = _number(row, "x"), _number(row, "y")
        if x not in STATIONS or y not in HEIGHTS:
            raise ValueError(f"Unexpected station or height at {(x, y)}")
        stations = cases.setdefault(name, {}).setdefault((start, end), {})
        profile = stations.setdefault(x, {})
        if y in profile:
            raise ValueError(f"Duplicate stress sample at {(name, start, end, x, y)}")
        profile[y] = dict(y=y, **{key: _number(row, key) for key in FIELDS})
    if not cases:
        raise ValueError("No stress profiles to display")
    result = []
    for name, windows in cases.items():
        run = dict(case=name, windows=[])
        for (start, end), profiles in sorted(windows.items()):
            stations = []
            for x in STATIONS:
                profile = profiles.get(x, {})
                if len(profile) != len(HEIGHTS):
                    raise ValueError(f"Incomplete profile at {(name, start, end, x)}")
                samples = [profile[y] for y in HEIGHTS]
                stations.append(dict(x=x, points=samples, errors=_errors(samples)))
            pooled = _errors([p for s in stations for p in s["points"]])
            run["windows"].append(
                dict(start=start, end=end, stations=stations, errors=pooled)
            )
        result.append(run)
    return result


def render(points):
    """Return an offline HTML document without writing any files."""
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
    data = json.dumps(collect(points), allow_nan=False, separators=(",", ":"))
    safe = data.replace("&", r"\u0026").replace("<", r"\u003c").replace(">", r"\u003e")
    script = template.split("<script>", 1)[1].split("</script>", 1)[0]
    digest = b64encode(sha256(script.encode("utf-8")).digest()).decode("ascii")
    return template.replace("__SCRIPT_HASH__", digest).replace(
        "__QUADRATIC_DATA__", safe
    )
