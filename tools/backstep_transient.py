"""Screen voxel_sst_backstep samples against the 2DBFS experiment.

Validating the mean flow requires separate evidence of convergence.
Pass cases together for identical measurement coverage. Wall scores stop at
x/H = 13. Both pressure traces use the floor tap at 11 H, excluded from
the floor RMS. Counts give covered observations versus all published points
through that cutoff. A blank means no common coverage or no clear recovery.
"""

import argparse
import csv
from dataclasses import dataclass
import math
from pathlib import Path
import sys

from backstep_compare import metrics, reattachment, sampler
import backstep_reference

ANCHOR = 11
WALL_END = 13
STATIONS = (1, 4, 6, 10)
META = "x_per_h,n,downstream_h,dt_max,samples,mode,backend,rho,nu,h,u_ref,nz,dz"
FIELDS = "step,time,i,j,x,y,u,v,k,omega,p"
WALLS = "step,time,wall,i,j,x,y,p,p_cell,shear_x,shear_y,k_flux,omega_flux"


@dataclass(frozen=True)
class Case:
    directory: Path
    x_per_h: int
    n: int
    downstream_h: int
    dt_max: float
    samples: int
    mode: str
    backend: str

    @property
    def nx(self):
        return (4 + self.downstream_h) * self.x_per_h

    @property
    def lip(self):
        return 4 * self.x_per_h

    def x(self, i):
        return (i + 0.5) / self.x_per_h - 4


def table(stream, header):
    rows = csv.reader(stream, strict=True)
    if next(rows, None) != header.split(","):
        raise ValueError(f"Unexpected header in {stream.name}")
    return rows


def record(rows, header):
    row = next(rows, None)
    if not row or len(row) != header.count(",") + 1:
        raise ValueError(
            f"Missing or malformed row for {header} at line {rows.line_num}"
        )
    return row


def metadata(directory):
    with (directory / "metadata.csv").open(newline="") as stream:
        rows = table(stream, META)
        row = record(rows, META)
        if next(rows, None) is not None:
            raise ValueError("Expected exactly one metadata row")
    c = Case(directory, *map(int, row[:3]), float(row[3]), int(row[4]), *row[5:7])
    if not (
        c.x_per_h > 0
        and c.downstream_h > 0
        and c.nx <= 256
        and 1 <= c.n <= 28
        and sys.float_info.min <= c.dt_max < math.inf
        and 1 <= c.samples < 2**32
        and c.mode in ("limited", "centered", "donor")
        and c.backend in ("mg", "cuda")
        and tuple(map(float, row[7:]))
        == (1, 1 / backstep_reference.RE_H, 1, 1, 4, 0.25)
    ):
        raise ValueError("Invalid 2DBFS grid, mode or physical scales")
    return c


def check_position(values, x, y):
    if not all(map(math.isfinite, values)):
        raise ValueError("Nonfinite snapshot data")
    if abs(values[0] - x) > 1e-12 or abs(values[1] - y) > 1e-12:
        raise ValueError(f"Expected grid position ({x}, {y})")


def wall_positions(c):
    expected = {}
    for i in range(c.nx):
        wall, j = ("plateau", c.n) if i < c.lip else ("floor", 0)
        expected[wall, i, j] = c.x(i), j / c.n
        expected["roof", i, 9 * c.n] = c.x(i), 9.0
    for j in range(c.n):
        expected["riser", c.lip, j] = 0.0, (j + 0.5) / c.n
    return expected


def snapshots(c):
    """Read one complete pair of wet-cell and wall tables at a time."""
    with (
        (c.directory / "fields.csv").open(newline="") as cells,
        (c.directory / "walls.csv").open(newline="") as panels,
    ):
        fields, walls = table(cells, FIELDS), table(panels, WALLS)
        previous = 0
        for time in range(1, c.samples + 1):
            step = None
            velocity = {}
            for i in range(c.nx):
                for j in range(c.n if i < c.lip else 0, 9 * c.n):
                    row = record(fields, FIELDS)
                    if step is None:
                        step = int(row[0])
                        if not previous < step < 2**64:
                            raise ValueError("Expected increasing snapshot steps")
                    if (int(row[0]), float(row[1]), int(row[2]), int(row[3])) != (
                        step,
                        time,
                        i,
                        j,
                    ):
                        raise ValueError(
                            f"Unexpected wet cell or clock at ({i}, {j}), t={time}"
                        )
                    values = tuple(map(float, row[4:]))
                    check_position(values, c.x(i), (j + 0.5) / c.n)
                    _, _, u, v, k, omega, _ = values
                    if k < 0 or omega <= 0:
                        raise ValueError("Invalid turbulence state")
                    velocity[i, j] = u, v

            expected = wall_positions(c)
            pressure = {"plateau": [], "floor": [], "roof": []}
            friction = {"plateau": [], "floor": []}
            for _ in range(len(expected)):
                row = record(walls, WALLS)
                if (int(row[0]), float(row[1])) != (step, time):
                    raise ValueError(f"Wall clock differs from fields at t={time}")
                wall = row[2]
                position = expected.pop((wall, int(row[3]), int(row[4])), None)
                if position is None:
                    raise ValueError("Duplicate or invalid wall panel")
                values = tuple(map(float, row[5:]))
                check_position(values, *position)
                # Surface pressure and signed fluid-on-wall traction,
                # each normalized by 0.5 rho Uref² = 0.5 Pa.
                x, _ = position
                if wall in pressure:
                    pressure[wall].append((x, 2 * values[2]))
                if wall in friction:
                    friction[wall].append((x, 2 * values[4]))
            for trace in (*pressure.values(), *friction.values()):
                trace.sort()
            yield step, time, velocity, pressure, friction
            previous = step
        if next(fields, None) is not None or next(walls, None) is not None:
            raise ValueError("Extra snapshot records")


@dataclass(frozen=True)
class Coverage:
    half_dx: float
    half_dy: float
    last_x: float

    def covers(self, x, *, roof=False):
        return -4 + self.half_dx <= x <= self.last_x and (
            roof or abs(x) >= self.half_dx
        )


def common_coverage(cases):
    return Coverage(
        max(0.5 / c.x_per_h for c in cases),
        max(0.5 / c.n for c in cases),
        min(c.x(c.nx - 1) for c in cases),
    )


def rms(pairs):
    return metrics("difference", pairs)["rms"] if pairs else None


def wall_scores(ref, support, pressure, friction):
    # Keep the two lower wall segments separate, even next to the lip.
    shear = {side: sampler(trace) for side, trace in friction.items()}
    cp = {side: sampler(trace) for side, trace in pressure.items()}

    def lower(traces, x):
        return traces["plateau" if x < 0 else "floor"](x)

    cf_points = [p for p in ref.friction if p.x <= WALL_END]
    pairs = [(p.cf, lower(shear, p.x)) for p in cf_points if support.covers(p.x)]
    floor = [(x, cf) for x, cf in friction["floor"] if x <= WALL_END]
    location, minimum = min(floor, key=lambda p: p[1])
    try:
        recovery, width = reattachment(floor)
    except ValueError:
        # A transient can have no reversal, an open bubble or a zero plateau.
        recovery = width = None

    result = dict(
        cp_anchor_x=ANCHOR,
        cf_count=len(pairs),
        cf_total=len(cf_points),
        cf_rms=rms(pairs),
        cf_min=minimum,
        cf_min_x=location,
        reattachment=recovery,
        bracket_width=width,
    )
    anchor = next((p.cp for p in ref.bottom if p.x == ANCHOR), None)
    if anchor is None:
        raise ValueError("Missing floor pressure datum at 11 H")
    datum = cp["floor"](ANCHOR) if support.covers(ANCHOR) else None
    for name, taps in (("bottom", ref.bottom), ("top", ref.top)):
        points = [
            p
            for p in taps
            if p.x <= WALL_END and not (name == "bottom" and p.x == ANCHOR)
        ]
        pairs = []
        for p in points:
            if datum is not None and support.covers(p.x, roof=name == "top"):
                predicted = lower(cp, p.x) if name == "bottom" else cp["roof"](p.x)
                pairs.append((p.cp - anchor, predicted - datum))
        result[name + "_cp_count"] = len(pairs)
        result[name + "_cp_total"] = len(points)
        result[name + "_cp_rms"] = rms(pairs)
    return result


def profile_scores(ref, c, support, velocity):
    result = {}
    for x in STATIONS:
        points = ref.profiles[x]
        covered = [
            p
            for p in points
            if support.covers(x) and support.half_dy <= p.y <= 9 - support.half_dy
        ]
        result[f"profile_count_{x}"] = len(covered)
        result[f"profile_total_{x}"] = len(points)
        # Integer x/H stations bisect adjacent cell centres on every grid.
        # Interpolate in x first, then linearly along the resulting column.
        i = (4 + x) * c.x_per_h
        for axis, name in enumerate(("u", "v")):
            pairs = []
            if covered:
                sample = sampler(
                    [
                        (
                            (j + 0.5) / c.n,
                            0.5 * (velocity[i - 1, j][axis] + velocity[i, j][axis]),
                        )
                        for j in range(9 * c.n)
                    ]
                )
                pairs = [(getattr(p, name), sample(p.y)) for p in covered]
            result[f"{name}_rms_{x}"] = rms(pairs)
    return result


def samples(c, window):
    """Apply equal weight to saved fields before computing any discrepancies."""
    if window is None:
        for step, time, velocity, pressure, friction in snapshots(c):
            yield dict(step=step, time=time), velocity, pressure, friction
        return

    start, end = window
    if not 1 <= start <= end <= c.samples:
        raise ValueError(f"Expected 1 <= START <= END <= {c.samples}")
    count = 0
    for step, time, velocities, pressures, shears in snapshots(c):
        if not start <= time <= end:
            continue
        count += 1
        last_step = step
        if count == 1:
            first_step = step
            velocity, pressure, friction = velocities, pressures, shears
            continue
        # Running means keep storage independent of the window length.
        for ij, (u, v) in velocities.items():
            a, b = velocity[ij]
            velocity[ij] = a + (u - a) / count, b + (v - b) / count
        # Complete, sorted panel traces have identical locations at each time.
        for mean, current in ((pressure, pressures), (friction, shears)):
            for side, trace in current.items():
                for index, (x, value) in enumerate(trace):
                    _, old = mean[side][index]
                    mean[side][index] = x, old + (value - old) / count

    if count != end - start + 1:
        raise ValueError("Incomplete mean window")
    clock = dict(
        first_step=first_step,
        last_step=last_step,
        first_time=start,
        last_time=end,
        sample_count=count,
    )
    yield clock, velocity, pressure, friction


def compare(ref, cases, window=None):
    support = common_coverage(cases)
    for c in cases:
        try:
            for clock, velocity, pressure, friction in samples(c, window):
                scores = wall_scores(ref, support, pressure, friction)
                scores.update(profile_scores(ref, c, support, velocity))
                if not all(math.isfinite(v) for v in scores.values() if v is not None):
                    raise ValueError("Nonfinite comparison result")
                yield dict(
                    case=c.directory.name,
                    mode=c.mode,
                    backend=c.backend,
                    x_per_h=c.x_per_h,
                    n=c.n,
                    downstream_h=c.downstream_h,
                    dt_max=c.dt_max,
                    **clock,
                    **scores,
                )
        except (ValueError, ArithmeticError, csv.Error) as exc:
            raise ValueError(f"{c.directory}: {exc}") from exc


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("measurements", type=Path)
    parser.add_argument("cases", type=Path, nargs="+")
    parser.add_argument(
        "--mean",
        type=int,
        nargs=2,
        metavar=("START", "END"),
        help="Score mean fields over the inclusive integer-second sample window",
    )
    args = parser.parse_args(argv)
    try:
        ref = backstep_reference.load(args.measurements)
        cases = [metadata(directory) for directory in args.cases]
        rows = list(compare(ref, cases, args.mean))
    except (OSError, ValueError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
