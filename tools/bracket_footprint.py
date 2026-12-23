"""Compare two centred bracket runs on the same grid, unrestricted first.

Use the seven CSVs required by bracket_wall_sources.py in each directory.
Check precisely which intact tangential columns changed independently of
their exported counts. Report signed selected minus unrestricted mean
loads over 6–12 ms. The source split explains the applied pressure reaction.
Surface loads describe the receiving wall, including the linear readout.
Graded runs retain the unrestricted links and report reduced counts by face.
"""

import argparse
import csv
import json
import math
from pathlib import Path

from bracket_depth import affected, columns as columns, patches, tile_areas
from bracket_pressure_balance import BALANCE, agree
from bracket_response import STRIP_CORES, responses, strip_selection, window
from bracket_wall_sources import analyse


def verify(before, after, control, selected):
    core = after["core"]
    if before["core"] != "full" or core not in STRIP_CORES:
        raise ValueError("Expected unrestricted then selected wall strips")
    outer = after.get("outer_strips")
    if (after["wall_method"].partition("#core=")[0] != before["wall_method"]
            or strip_selection(after["wall_method"], after["wall_strips"])
            != (core, outer, after.get("first_layers"))):
        raise ValueError("Wall methods differ beyond the core selection")
    for key in ("edge", "intervals_s", "target_m_s", "ramp_s", "patches", "wall_strips",
                "strip_depth_m", "conflicts"):
        if before[key] != after[key]:
            raise ValueError(f"Different {key} in footprint comparison")
    if (len(control) != before["columns"] or len(selected) != after["columns"]
            or len(control)-len(selected) != after["excluded"]):
        raise ValueError("Strip counts disagree with recovered links")
    areas = tile_areas()
    changed = dict.fromkeys(before["faces"], 0)
    for link, support in control.items():
        face, _, _ = link
        if affected(core, face, support, areas):
            changed[face] += 1
            if outer is None:
                continue
        if selected.get(link) != support:
            raise ValueError(f"Missing or changed retained link at {link}")
    changed["Total"] = sum(changed.values())
    if outer is not None:
        if after["excluded"] or changed["Total"] != after.get("reduced_columns"):
            raise ValueError("Graded columns disagree with unrestricted support")
    elif changed["Total"] != after["excluded"]:
        raise ValueError("Unexpected links retained by the selected footprint")
    return changed


def pressure(folder, summary):
    """Disjoint pressure terms. Subtract direct links from primary once."""
    _, rows, _ = responses(folder/"balance.csv", columns=BALANCE)
    hold = rows[-summary["hold_steps"]:]
    for r in hold:
        r["reconstruction_n"] = r["force_n"] - r["cell_force_n"]
    result = window(hold, summary["start_s"])
    stages = result["mean_stage_n"]
    wall = summary["faces"]["Total"]
    terms = dict(direct_n=wall["fallback_n"]+wall["wall_n"],
                 internal_primary_n=wall["primary_n"]-wall["wall_n"],
                 transverse_n=wall["transverse_n"],
                 bulk_viscosity_n=stages["viscosity"]["total"]-wall["total_n"],
                 prescribed_n=result["mean_prescribed_n"], residual_n=result["mean_residual_n"])
    for stage in ("prior", "transport", "forcing", "inlet"):
        terms[stage+"_n"] = stages[stage]["total"]
    agree(math.fsum(terms.values()), result["mean_force_n"], "Applied pressure terms")
    return dict(applied_n=result["mean_force_n"], **terms)


def difference(before, after):
    return {k: after[k]-v for k, v in before.items()}


def compare(control, selected):
    """Each input contains the verified summary, recovered links and pressure terms."""
    before, after = control[0], selected[0]
    changed = verify(before, after, control[1], selected[1])
    graded = "outer_strips" in after
    faces = {}
    for name, base in before["faces"].items():
        change = difference(base, after["faces"][name])
        faces[name] = dict(excluded=0 if graded else changed[name], drag_n=change["pressure_n"]+change["shear_n"],
                           **change)
        if graded:
            faces[name]["reduced_columns"] = changed[name]
    grade = {key: after[key] for key in ("outer_strips", "reduced_columns", "first_layers") if key in after}
    return dict(edge=after["edge"], wall_method=after["wall_method"], hold_steps=after["hold_steps"],
                start_s=after["start_s"], end_s=after["end_s"], control_columns=before["columns"],
                selected_columns=after["columns"], conflicts=after["conflicts"],
                pressure_change=difference(control[2], selected[2]), face_changes=faces, **grade)


def read(folder):
    summary = analyse(folder)
    edge = summary["edge"]
    return summary, columns(patches(folder, edge), edge), pressure(folder, summary)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("unrestricted", type=Path)
    parser.add_argument("selected", type=Path)
    args = parser.parse_args()
    try:
        comparison = compare(read(args.unrestricted), read(args.selected))
        print(json.dumps(comparison, ensure_ascii=False, allow_nan=False, indent=2))
    except (OSError, ValueError, ArithmeticError, csv.Error) as error:
        parser.error(str(error))
