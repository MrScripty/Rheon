"""Build a standalone developing-plate study from four local CSV tables."""

import argparse
import csv
import json
import math
from pathlib import Path

from plate_balances import CONFIG


_KEY = "case step time".split()
_POINT = "station method".split()
_MATCH = "match_x match_cf match_cf_bias_pct".split()
_COLUMNS = {
    "history": CONFIG
    + "interval_steps retries courant div_max residual_fraction closure_fraction".split()
    + "top_face_v_jump_rms outlet_u_first outlet_backflow_m3_s".split(),
    "streamwise": "i x re_theta cf u_top v_top p_top".split(),
    "stations": _POINT
    + (
        "x re_theta_dns re_theta_ref re_theta_in re_theta cf_dns cf_ref cf "
        "cf_bias_pct cf_sampling_pct growth_bias_pct u_rms_pct k_rms_pct v_rms_pct "
        "y_plus match_count"
    ).split()
    + _MATCH,
    "profiles": _POINT + "j y y_plus u_ref u v_ref v k_ref k".split(),
}


def _value(field, raw):
    if (
        field in _MATCH or field.endswith("_rms_pct") or field == "top_face_v_jump_rms"
    ) and not raw:
        return None
    if field in ("case", "mode", "method") and raw.strip():
        return raw
    if field in ("step", "nx", "ny", "samples", "i", "j", "station", "match_count"):
        return int(raw)
    value = float(raw)
    if not math.isfinite(value):
        raise ValueError(f"Nonfinite {field}")
    return value


def _rows(folder, name):
    path = (folder / f"{name}.csv").resolve(strict=True)
    if not path.is_relative_to(folder) or not path.is_file():
        raise ValueError(f"Expected {name}.csv within the report directory")
    fields = _KEY + _COLUMNS[name]
    with path.open(encoding="utf8", newline="") as stream:
        rows = csv.DictReader(stream, strict=True)
        names = rows.fieldnames or []
        if len(names) != len(set(names)) or not set(fields).issubset(names):
            raise ValueError(f"Invalid header in {name}.csv")
        for row in rows:
            if None in row or None in row.values():
                raise ValueError(f"Invalid row in {name}.csv at line {rows.line_num}")
            try:
                data = {k: _value(k, row[k]) for k in fields}
            except ValueError as exc:
                raise ValueError(f"{name}.csv line {rows.line_num}: {exc}") from exc
            yield (data["case"], data["time"]), data


def collect(folder):
    """Join on case, time and step. Preserve missing station estimates as gaps."""
    folder = Path(folder).resolve(strict=True)
    snapshots, stations, references, configs = {}, {}, {}, {}
    for key, row in _rows(folder, "history"):
        config = tuple(row[k] for k in CONFIG)
        if key in snapshots or configs.setdefault(key[0], config) != config:
            raise ValueError(f"Duplicate or inconsistent history for {key}")
        if (
            row["mode"]
            not in ("profile", "flat", "flush", "normal", "donor", "limited")
            or min(row[k] for k in CONFIG + ["time", "step"] if k != "mode") <= 0
        ):
            raise ValueError(f"Invalid case configuration for {key}")
        snapshots[key] = dict(row, stations=[], stream=[])
    if not snapshots:
        raise ValueError("No history snapshots")

    for name in ("streamwise", "stations", "profiles"):
        for key, row in _rows(folder, name):
            sample = snapshots.get(key)
            if not sample or row["step"] != sample["step"]:
                raise ValueError(f"{name} does not match history for {key}")
            if name == "streamwise":
                stream = sample["stream"]
                if row["i"] != len(stream) or stream and row["x"] <= stream[-1]["x"]:
                    raise ValueError(f"Unexpected streamwise sample for {key}")
                stream.append({k: row[k] for k in _COLUMNS[name][1:]})
                continue

            number, method = row["station"], row["method"]
            label = key, number, method
            if name == "stations":
                if method not in ("edge", "momentum") or number < 1:
                    raise ValueError(f"Unknown station or method for {label}")
                if label in stations:
                    raise ValueError(f"Duplicate station for {label}")
                ref = row["re_theta_dns"], row["cf_dns"]
                if references.setdefault(number, ref) != ref:
                    raise ValueError(f"Inconsistent DNS station for {label}")
                count = row["match_count"]
                if count < 0 or any(
                    (row[k] is not None) != (count == 1) for k in _MATCH
                ):
                    raise ValueError(f"Inconsistent thickness crossing for {label}")
                stations[label] = dict(row, profile=[])
                sample["stations"].append(stations[label])
            else:
                if label not in stations:
                    raise ValueError(f"Unmatched profile for {label}")
                profile = stations[label]["profile"]
                if row["j"] != len(profile) or any(
                    row[k] <= (profile[-1][k] if profile else 0)
                    for k in ("y", "y_plus")
                ):
                    raise ValueError(f"Unexpected wall distance or layer for {label}")
                profile.append({k: row[k] for k in _COLUMNS[name][3:]})

    if not stations:
        raise ValueError("No downstream stations")
    for key, sample in snapshots.items():
        if len(sample["stream"]) != sample["nx"] or any(
            len(s["profile"]) != sample["ny"] for s in sample["stations"]
        ):
            raise ValueError(f"Incomplete stream or profile for {key}")
    return [snapshots[key] for key in sorted(snapshots)]


def report(folder, output):
    """Create a new HTML file only after validating and encoding the tables."""
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf8")
    data = json.dumps(collect(folder), separators=(",", ":"), allow_nan=False)
    page = template.replace("__DEVELOPING_PLATE__", data.replace("<", r"\u003c"))
    with Path(output).open("x", encoding="utf8") as stream:
        stream.write(page)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report_dir", type=Path)
    parser.add_argument("new_html", type=Path)
    args = parser.parse_args()
    try:
        report(args.report_dir, args.new_html)
    except (ValueError, OSError, csv.Error) as error:
        parser.error(str(error))
