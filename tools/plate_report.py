"""Build an offline comparison from the four tables written by plate_compare.py."""

import argparse
import csv
import json
import math
from pathlib import Path
from tempfile import NamedTemporaryFile


def _number(raw):
    value = float(raw)
    if not math.isfinite(value):
        raise ValueError("Nonfinite plate result")
    return value


def _flag(raw):
    if raw not in ("True", "False"):
        raise ValueError("Invalid plate flag")
    return raw == "True"


def _rows(folder, name, runs):
    with (folder / f"{name}.csv").open(encoding="utf8", newline="") as stream:
        rows = csv.DictReader(stream, strict=True)
        if not rows.fieldnames or len(set(rows.fieldnames)) != len(rows.fieldnames):
            raise ValueError(f"Bad header in {name}")
        for row in rows:
            if None in row or None in row.values() or not row["case"]:
                raise ValueError(f"Bad row in {name}")
            case = row["case"]
            if case.startswith("zero") or _number(row["k_inf"]) == 0:
                continue
            config = tuple(
                row[key]
                for key in "nx ny height re_l k_inf omega_inf dt_max lid donor matched".split()
            )
            if name == "history":
                runs.setdefault(case, config)
            if runs.get(case) != config:
                raise ValueError(f"Mismatched plate configuration in {name}")
            yield (case, _number(row["time"])), row


def _values(row, names):
    return {key: _number(row[key]) for key in names.split()}


def collect(folder):
    """Keep absent stations empty and all crossings separate, ordered along x."""
    samples = {}
    stations = {}
    runs = {}
    for key, row in _rows(folder, "history", runs):
        if key in samples:
            raise ValueError("Duplicate history entry")
        sample = _values(
            row,
            "nx ny height re_l k_inf omega_inf dt_max uncapped produced eddy_work re_theta_max station_count crossings",
        )
        flags = {name: _flag(row[name]) for name in ("matched", "donor", "lid")}
        samples[key] = dict(
            sample, **flags, case=key[0], time=key[1], stream=[], stations=[]
        )
    if not samples:
        raise ValueError("No turbulent plate cases")
    for key, row in _rows(folder, "streamwise", runs):
        data = samples[key]["stream"]
        if len(data) != int(row["x_index"]):
            raise ValueError("Unexpected streamwise index")
        data.append([_number(row[k]) for k in ("x", "cf", "re_theta")])
    for key, row in _rows(folder, "stations", runs):
        station = _values(
            row, "re_theta crossing crossings x cf cf_ref cf_bias_pct cells"
        )
        for name in ("u_relative_pct", "near_u_relative_pct", "y_plus_first"):
            station[name] = _number(row[name]) if row[name] else None
        station["profile"] = []
        label = (key, station["re_theta"], station["crossing"])
        if label in stations:
            raise ValueError("Duplicate station crossing")
        stations[label] = station
        samples[key]["stations"].append(station)
    for key, row in _rows(folder, "profiles", runs):
        point = stations[key, _number(row["re_theta"]), int(row["crossing"])]
        if (
            point["x"] != _number(row["x"])
            or point["crossings"] != int(row["crossings"])
            or len(point["profile"]) != int(row["y_index"])
        ):
            raise ValueError("Profile does not match the station crossing")
        y = _number(row["y_plus_ref"])
        if y <= 0 or (point["profile"] and y <= point["profile"][-1][0]):
            raise ValueError("Unexpected DNS wall distance")
        point["profile"].append([y, _number(row["u"]), _number(row["u_ref"])])
    for sample in samples.values():
        matches = sample["stations"]
        groups = {m["re_theta"] for m in matches}
        if (
            not sample["stream"]
            or len(sample["stream"]) != sample["nx"]
            or len(matches) != sample["crossings"]
            or len(groups) != sample["station_count"]
        ):
            raise ValueError("Incomplete plate snapshot")
        for re in groups:
            hits = sorted(
                (m for m in matches if m["re_theta"] == re), key=lambda m: m["x"]
            )
            for index, m in enumerate(hits, 1):
                if (
                    m["crossing"] != index
                    or m["crossings"] != len(hits)
                    or m["cells"] != len(m["profile"])
                    or bool(m["cells"]) != (m["u_relative_pct"] is not None)
                ):
                    raise ValueError("Incomplete station or profile")
    return [samples[key] for key in sorted(samples)]


def report(folder):
    folder = Path(folder)
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf8")
    data = json.dumps(collect(folder), separators=(",", ":"), allow_nan=False)
    page = template.replace("__PLATE_DATA__", data.replace("<", r"\u003c"))
    with NamedTemporaryFile(
        mode="w", dir=folder, encoding="utf8", delete=False
    ) as stream:
        temp = Path(stream.name)
        try:
            stream.write(page)
            stream.close()
            temp.replace(folder / "index.html")
        finally:
            temp.unlink(missing_ok=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    try:
        report(parser.parse_args().directory)
    except (KeyError, ValueError, OSError, csv.Error) as error:
        parser.error(f"Cannot render plate report: {error}")
