"""Build a self-contained view of graded_growth_study.tables().

Only the plotted fields and their numeric equivalents travel to the
browser. Every profile must match its station and time window. A missing
crossing or unavailable reference remains null in the embedded data.
"""

from base64 import b64encode
from hashlib import sha256
import json
import math
from pathlib import Path

import backstep_growth as growth

CONFIG = (
    "x_per_h",
    "height",
    "nz",
    "disturbance_m_s",
    "inlet_amplitude",
    "vortex_amplitude_m_s",
    "vortex_frequency_hz",
)
METRICS = (
    "width_h",
    "measured_width_h",
    "cfl3d_width_h",
    "peak_shear_pa",
    "combined_peak_shear_pa",
    "measured_peak_shear_pa",
    "cfl3d_peak_shear_pa",
)
PROFILE = (
    "measured_u",
    "u",
    "cfl3d_u",
    "measured_shear_pa",
    "modeled_pa",
    "combined_shear_pa",
    "cfl3d_shear_pa",
    "temporal_shear_pa",
    "stationary_uv",
)


def number(row, key, *, missing=False):
    if key not in row:
        raise ValueError(f"Missing growth field {key}")
    value = row[key]
    if value is None and missing:
        return None
    if type(value) not in (float, int) or not math.isfinite(value):
        raise ValueError(f"Expected finite growth field {key}")
    return value


def key_for(row):
    name = row.get("case")
    if not isinstance(name, str) or not name.strip():
        raise ValueError("Expected a growth case name")
    start, end, x = (number(row, k) for k in ("start_s", "end_s", "x"))
    if not 0 <= start < end or x not in growth.STATIONS:
        raise ValueError(f"Invalid window or station in {name}")
    return name, start, end, x


def collect(summaries, points):
    cases, windows, stations = {}, {}, {}
    for row in summaries:
        key = key_for(row)
        name, start, end, x = key
        if key in stations:
            raise ValueError(f"Duplicate station {key}")
        run = dict(vortex_amplitude_m_s=0.0, vortex_frequency_hz=0.0) | row
        config = {k: number(run, k) for k in CONFIG}
        mode = row.get("mode")
        if mode not in ("donor", "limited"):
            raise ValueError(f"Invalid transport mode in {name}")
        config.update(mode=mode, case=name)
        if cases.setdefault(name, config) != config:
            raise ValueError(f"Inconsistent settings for {name}")
        windows.setdefault(name, set()).add((start, end))
        stations[key] = dict(
            x=x,
            **{k: number(row, k, missing=True) for k in METRICS},
            temporal_shear_rms_pa=number(row, "temporal_shear_rms_pa"),
            stationary_shear_rms_pa=number(row, "stationary_shear_rms_pa"),
            points={},
        )
    if not cases:
        raise ValueError("No growth comparisons to display")

    for row in points:
        key = key_for(row)
        if key not in stations:
            raise ValueError(f"Profile has no matching station {key}")
        y = number(row, "y")
        group = stations[key]["points"]
        if y in group:
            raise ValueError(f"Duplicate height {y} at {key}")
        fields = {k: number(row, k, missing=k.startswith("cfl3d_")) for k in PROFILE}
        # Both terms transfer X momentum downward when positive. The
        # source table retains the covariance sign on the stationary term.
        fields["stationary_shear_pa"] = -fields.pop("stationary_uv")
        group[y] = dict(y=y, **fields)

    result = []
    for name, config in cases.items():
        run = dict(config, windows=[])
        for start, end in sorted(windows[name]):
            rows = []
            for x in growth.STATIONS:
                key = name, start, end, x
                if key not in stations:
                    raise ValueError(f"Missing station {key}")
                station = stations[key]
                heights = growth.UPPER if x == 0 else growth.HEIGHTS
                if tuple(sorted(station["points"])) != heights:
                    raise ValueError(f"Incomplete profile at {key}")
                station["points"] = [station["points"][y] for y in heights]
                rows.append(station)
            run["windows"].append(dict(start=start, end=end, stations=rows))
        result.append(run)
    return result


def render(summaries, points):
    """Return a standalone HTML document without creating or modifying files."""
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
    data = json.dumps(
        collect(summaries, points), allow_nan=False, separators=(",", ":")
    )
    # Keep user-controlled strings inside JSON, even in the HTML script parser.
    safe = data.replace("&", r"\u0026").replace("<", r"\u003c").replace(">", r"\u003e")
    script = template.split("<script>", 1)[1].split("</script>", 1)[0]
    digest = b64encode(sha256(script.encode("utf-8")).digest()).decode("ascii")
    return template.replace("__SCRIPT_HASH__", digest).replace("__GROWTH_DATA__", safe)
