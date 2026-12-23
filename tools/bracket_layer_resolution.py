"""Run the fixed wet-fraction experiment with two matched time grids.

Each plate uses the same outer acceleration. Only its normal spacing varies.
Pass --html NAME.html for the offline chart. The CSV goes to standard output.
"""

import argparse
import csv
import json
from pathlib import Path
import sys

from bracket_layer import METHODS, case


def sweep(edges=(96, 128, 256, 512, 1024, 2048), clocks=(512, 1024)):
    for method in METHODS:
        for steps in clocks:
            for source in (96, 128):
                baseline = {}
                for edge in edges:
                    for row in case(edge, (0., 0., 0.), method, steps, wet_from_edge=source):
                        force = row["viscous_x_n"]
                        ref = baseline.setdefault((row["window"], row["face"]), force)
                        yield dict(row, delta_viscous_x_n=force-ref)


def export(rows, stream, html=None):
    if html is not None:
        marker = "__LAYER_DATA__"
        template = Path(__file__).with_name("bracket_layer.html").read_text(encoding="utf-8")
        if template.count(marker) != 1:
            raise ValueError("Missing or ambiguous layer marker")
        data = json.dumps(rows, allow_nan=False, separators=(",", ":")).replace("<", r"\u003c")
        with Path(html).open("x", encoding="utf-8") as output:
            output.write(template.replace(marker, data))
    writer = csv.DictWriter(stream, fieldnames=rows[0], lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--html", type=Path)
    args = parser.parse_args()
    try:
        if args.html is not None and args.html.exists():
            parser.error(f"Output already exists at {args.html}")
        export(list(sweep()), sys.stdout, args.html)
    except (OSError, ValueError, csv.Error) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
