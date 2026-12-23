"""Audit paired graded 2DBFS inlets in consecutive windows of whole seconds.

ROOT/donor and ROOT/limited must contain identical sets of case directories.
Each run needs complete histories including transport.csv. Scores use the
mean wall and profile fields at the inclusive integer-second sample times.
Pooled U and V errors weight every covered observation equally.

Rate is the imposed volume flux in m³/s integrated across the full span.
Budget maxima cover every accepted step in the window, including steps before
the first snapshot. Flow residuals are absolute. dt_history compares accepted
steps since startup, while window_dt_match checks the current window alone.
Positive advection_loss_j denotes kinetic energy removed by advection after
excluding boundary transport and divergence work.
wake_rms_m_s is the RMS of the saved spanwise fluctuation norms.
"""

import argparse
import csv
from pathlib import Path
import sys

import backstep_reference
from graded_transport_compare import paired_windows

WINDOW = 40


def compare(ref, root, window=WINDOW):
    donor, limited = root / "donor", root / "limited"
    names = {p.name for p in donor.iterdir() if p.is_dir()}
    other = {p.name for p in limited.iterdir() if p.is_dir()}
    if names != other:
        raise ValueError(f"Unpaired case directories {sorted(names ^ other)}")
    if not names:
        raise ValueError("Expected at least one paired case")
    for name in sorted(names):
        try:
            for common, rate, base, trial in paired_windows(
                ref, donor / name, limited / name, window=window, audit=True
            ):
                for mode, scores in (("donor", base), ("limited", trial)):
                    yield {
                        "case": name,
                        "mode": mode,
                        "first_time": common["first_time"],
                        "last_time": common["last_time"],
                        "rate": rate,
                        **common,
                        **scores,
                    }
        except (ValueError, ArithmeticError, csv.Error) as exc:
            raise ValueError(f"{name}: {exc}") from exc


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("ref_dir", type=Path)
    parser.add_argument("root", type=Path)
    parser.add_argument(
        "--window",
        type=int,
        default=WINDOW,
        metavar="SECONDS",
        help="Positive integer dividing each run duration (default %(default)s)",
    )
    args = parser.parse_args(argv)
    try:
        ref = backstep_reference.load(args.ref_dir)
        rows = list(compare(ref, args.root, args.window))
    except (OSError, ValueError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
