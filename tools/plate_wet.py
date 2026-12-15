"""Audit logs from wet_sweep and compare each accepted case with Stokes flow.

Use --limits to list rejected trials with the explicit stability number.
Use --profiles for separate spatial bins or --density for comparisons
at eight matched wall placements. All errors are fractional except
for dimensional columns with unit suffixes. The imposed speed is in X.
"""

import argparse
import csv
from dataclasses import dataclass, replace
import math
from pathlib import Path
import sys

from plate_transition import (BUDGET, END, Case, Sample, profile, reference,
                              summarize, validate)
from plate_transition_reference import shear_pa

WORK = (*BUDGET, "stability", "kick_work_j")
PLACEMENTS = (1., .88, .50, .32, .16, .08, .04, .02)
WET = PLACEMENTS + tuple(2.**-b for b in range(6, 17, 2))
GRIDS = (64, 128, 192, 256)
ERRORS = ("rms_speed_error", "rms_speed_error_m_s", "rms_shear_error",
          "rms_endpoint_error", "impulse_error", "ramp_error", "hold_error")


@dataclass(frozen=True, order=True)
class WetCase(Case):
    minimum: int

    def layers(self, split, wet):
        # Depth is 1/128 m. If it ends within the first cell the
        # unrefined remainder is a separate volume.
        fine = min(wet, self.normal/128)
        return max(int(fine*split+.5), self.minimum if wet < 1. else 1)

    def extra_slots(self):
        """Count extra fine layers on both horizontal faces independently."""
        base = replace(self, minimum=1)
        def extra(split, wet):
            return self.layers(split, wet)-base.layers(split, wet)
        side = self.lateral//2
        per_face = 2*side*(side-1)
        band = self.band_columns()
        bottom = 1-self.wet if self.wet < 1. else 1.
        return (band*extra(self.reduced, self.wet)
                + (per_face-band)*extra(16, self.wet)
                + per_face*extra(16, bottom))


def parse(lines):
    current, samples = None, []
    seen = set()
    for line in lines:
        if "test result: FAILED" in line or "panicked at" in line:
            raise ValueError("Failed Rust plate run")
        kind, _, text = line.rpartition(" ... ")[2].strip().partition(" ")
        if kind not in ("WET", "WORK", "LIMIT"):
            continue
        fields = text.split(",")
        if len(fields) != 8+{"WET": 11, "WORK": len(WORK), "LIMIT": 1}[kind]:
            raise ValueError("Wrong number of wet plate fields")
        c = WetCase(int(fields[0]), int(fields[1]), float(fields[2]), *map(int, fields[3:8]))
        if (c.normal not in GRIDS or c.lateral != 32 or c.wet not in WET
                or c.axis not in (0, 2) or c.width != 4 or c.steps not in (24, 48, 96)
                or c.reduced not in (2, 4, 8) or not 1 <= c.minimum <= min(4, c.reduced)):
            raise ValueError(f"Unknown plate configuration {c}")
        if c in seen or current not in (None, c):
            raise ValueError(f"Duplicate or interleaved wet plate {c}")
        values = list(map(float, fields[8:]))
        if not all(map(math.isfinite, values)):
            raise ValueError("Nonfinite wet plate data")
        if kind == "WET":
            current = c
            step, i = divmod(len(samples), c.bins)
            if values[:2] != [step+1, i]:
                raise ValueError("Incorrect step or bin")
            samples.append(Sample(*values[2:]))
            continue
        if kind == "WORK":
            budget = dict(zip(WORK, values, strict=True))
            if not 0 < budget["stability"] <= 1:
                raise ValueError("Invalid accepted clock")
            validate(c, budget, samples)
        else:
            if samples or values[0] <= 1.:
                raise ValueError("Invalid rejected clock")
            budget = dict(stability=values[0])
        seen.add(c)
        yield c, budget, samples
        current, samples = None, []
    if current is not None or not seen:
        raise ValueError("Incomplete wet plate log")


def metrics(c, samples, i):
    row = profile(c, samples, i)
    cells = samples[i::c.bins]
    _, speed = reference(c.normal, c.wet, c.steps)
    exact = [shear_pa(END*j/c.steps) for j in range(1, c.steps+1)]
    shear_sq = math.fsum((s.endpoint-v)**2 for s, v in zip(cells, exact, strict=True))
    row["rms_endpoint_error"] = math.sqrt(shear_sq/math.fsum(v*v for v in exact))
    row["rms_speed_error_m_s"] = row["rms_speed_error"]*math.sqrt(math.fsum(u*u for u in speed)/c.steps)
    row["final_speed_error_m_s"] = cells[-1].speed-speed[-1]
    return row


def analyse(paths, *, profiles=False, limits=False):
    cases = {}
    for path in paths:
        with Path(path).open() as stream:
            for c, budget, samples in parse(stream):
                if c in cases:
                    raise ValueError(f"Repeated case {c}")
                cases[c] = budget, samples
    output = []
    for c, (budget, samples) in sorted(cases.items()):
        base = replace(c, minimum=1)
        for m in range(1, min(c.reduced, 4)+1):
            if replace(c, minimum=m) not in cases:
                raise ValueError(f"Missing first layer count {m} for {c}")
        before, control = cases[base]
        if budget["stability"] != before["stability"]:
            raise ValueError("Changing the implicit layers changed the explicit stability number")
        if not samples:
            if limits:
                output.append(dict(**vars(c), **budget, max_dt_s=END/c.steps/budget["stability"]))
            continue
        if (budget["columns"] != before["columns"]
                or budget["profile_scalars"]-before["profile_scalars"] != c.extra_slots()):
            raise ValueError(f"Profile storage disagrees with the two wet surfaces {c}")
        if not c.extra_slots() and (samples != control or budget != before):
            raise ValueError(f"Inactive minimum changed the solution {c}")
        if limits:
            continue
        rows = [metrics(c, samples, i) for i in range(c.bins)]
        info = dict(first_band=c.layers(c.reduced, c.wet), first_full=c.layers(16, c.wet),
                    extra_slots=c.extra_slots())
        if profiles:
            output.extend(dict(**vars(c), **info, **r) for r in rows)
        else:
            row = summarize(c, budget, rows)
            row["final_speed_error_m_s"] = math.fsum(r["final_speed_error_m_s"] for r in rows)/c.bins
            row.update(info)
            output.append(row)
    return output


def density_comparison(rows):
    """Hold the clock, layer count per voxel and band geometry fixed.

    Each position gets equal weight. Report where the worst error occurs
    and how often refinement reduced the magnitude at the same position.
    """
    cases = {}
    for row in rows:
        if (row["lateral"], row["steps"], row["axis"], row["width"], row["reduced"]) != (
                32, 24, 0, 4, 8) or row["wet"] not in PLACEMENTS:
            continue
        key = row["normal"], row["minimum"], row["wet"]
        if key in cases:
            raise ValueError(f"Duplicate density comparison {key}")
        cases[key] = row
    result = []
    for m in range(1, 5):
        previous = {}
        for n in GRIDS:
            if any((n, m, w) not in cases for w in PLACEMENTS):
                raise ValueError(f"Missing matched 0.5 ms run at {n}/m with minimum {m}")
            for field in ERRORS:
                errors = [abs(cases[n, m, w][field]) for w in PLACEMENTS]
                worst = max(errors)
                improved = unchanged = None
                if field in previous:
                    pairs = list(zip(errors, previous[field], strict=True))
                    improved = sum(a < b for a, b in pairs)
                    unchanged = sum(a == b for a, b in pairs)
                result.append(dict(minimum=m, normal=n, metric=field, placements=len(errors),
                                   rms=math.sqrt(math.fsum(v*v for v in errors)/len(errors)),
                                   worst=worst, worst_wet=PLACEMENTS[errors.index(worst)],
                                   improved=improved, unchanged=unchanged))
                previous[field] = errors
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", nargs="+", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--profiles", action="store_true")
    mode.add_argument("--limits", action="store_true")
    mode.add_argument("--density", action="store_true")
    args = parser.parse_args()
    try:
        results = analyse(args.logs, profiles=args.profiles, limits=args.limits)
        if args.density:
            results = density_comparison(results)
        if results:
            writer = csv.DictWriter(sys.stdout, fieldnames=results[0])
            writer.writeheader()
            writer.writerows(results)
    except (OSError, ValueError, ArithmeticError) as error:
        parser.error(str(error))
