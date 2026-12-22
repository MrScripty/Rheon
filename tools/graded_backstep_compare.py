"""Score graded 2DBFS runs against the pinned Driver–Seegmiller measurements.

Use the same measurement subset as the two-cells-per-H control even on
finer meshes. Station velocities already lie at the requested X sections.
An inclusive mean window averages saved fields before calculating RMS
errors or finding reattachment. An empty crossing is unresolved.
"""

import argparse
import csv
from dataclasses import dataclass
import math
from pathlib import Path
import sys

import backstep_reference
from backstep_compare import sampler
from backstep_transient import Coverage, STATIONS, record, rms, table, wall_scores

META = "x_per_h,downstream_h,dt_max,samples,nz,span_h,ny,height"
INLET = "j,y_low,y_high,u,v_high,k,omega"
PROFILES = "step,time,x,j,y,u,v"
WALLS = "step,time,i,x,p_low,p_high,shear_low,shear_high"
SUPPORT = Coverage(half_dx=0.25, half_dy=0.25, last_x=13.75)


@dataclass(frozen=True)
class Case:
    directory: Path
    x_per_h: int
    downstream_h: int
    dt_max: float
    samples: int
    nz: int
    span_h: float
    ny: int
    height: int

    @property
    def nx(self):
        return (4 + self.downstream_h) * self.x_per_h

    def x(self, i):
        return (i + 0.5) / self.x_per_h - 4


def metadata(directory):
    with (directory / "metadata.csv").open(newline="") as stream:
        rows = table(stream, META)
        row = record(rows, META)
        if next(rows, None) is not None:
            raise ValueError("Expected exactly one metadata row")
    c = Case(
        directory,
        *map(int, row[:2]),
        float(row[2]),
        *map(int, row[3:5]),
        float(row[5]),
        *map(int, row[6:]),
    )
    if not (
        c.x_per_h >= 2
        and c.downstream_h >= 14
        and c.nx <= 256
        and 4 <= c.ny <= 256
        and 1 <= c.height <= c.ny - 2
        and (c.nz == 1 or 4 <= c.nz <= 256)
        and sys.float_info.min <= c.span_h / c.nz < math.inf
        and sys.float_info.min <= c.dt_max < math.inf
        and 1 <= c.samples < 2**32
        and c.samples / c.dt_max <= 2**32 - 1
    ):
        raise ValueError("Invalid mesh, timing or insufficient X coverage")
    return c


def numbers(fields):
    values = tuple(map(float, fields))
    if not all(map(math.isfinite, values)):
        raise ValueError("Nonfinite field or coordinate")
    return values


def centres(c):
    y = []
    previous = 0.0
    flow = False
    with (c.directory / "inlet.csv").open(newline="") as stream:
        rows = table(stream, INLET)
        for j in range(c.ny):
            row = record(rows, INLET)
            low, high, u, v, k, omega = numbers(row[1:])
            centre = (low + high) / 2
            if (
                int(row[0]) != j
                or low != previous
                or not low < centre < high
                or (j == c.height and low != 1)
                or (j < c.height and (u, v, k, omega) != (0, 0, 1e-6, 10))
                or (j + 1 == c.ny and v != 0)
                or min(u, k) < 0
                or omega <= 0
            ):
                raise ValueError(f"Invalid inlet at layer {j}")
            y.append(centre)
            previous = high
            flow |= u > 0
        if not flow or previous != 9 or next(rows, None) is not None:
            raise ValueError("Invalid inlet extent or no positive flow")
    if y[0] > SUPPORT.half_dy or y[-1] < 9 - SUPPORT.half_dy:
        raise ValueError("Insufficient Y coverage for the historical stations")
    return y


def wall_snapshot(walls, c, step, time):
    """Read one complete row of panels in increasing X at the expected step."""
    fields = {"p_low": [], "p_high": [], "shear_low": []}
    for i in range(c.nx):
        row = record(walls, WALLS)
        x, low, high, shear, _ = numbers(row[3:])
        if (int(row[0]), float(row[1]), int(row[2])) != (step, time, i) or abs(
            x - c.x(i)
        ) > 1e-12:
            raise ValueError(f"Invalid wall at i={i}, t={time}")
        fields["p_low"].append(low)
        fields["p_high"].append(high)
        fields["shear_low"].append(shear)
    return fields


def snapshots(c, y):
    """Read the two tables together, checking every position and clock."""
    with (
        (c.directory / "profiles.csv").open(newline="") as cells,
        (c.directory / "walls.csv").open(newline="") as panels,
    ):
        profiles, walls = table(cells, PROFILES), table(panels, WALLS)
        previous = 0
        for time in range(1, c.samples + 1):
            step = None
            fields = {}
            for x in STATIONS:
                fields["u", x], fields["v", x] = [], []
                for j, centre in enumerate(y):
                    row = record(profiles, PROFILES)
                    if step is None:
                        step = int(row[0])
                        if not previous < step < 2**64:
                            raise ValueError("Expected increasing snapshot steps")
                    pos, u, v = numbers(row[4:])
                    if (int(row[0]), float(row[1]), float(row[2]), int(row[3])) != (
                        step,
                        time,
                        x,
                        j,
                    ) or abs(pos - centre) > 1e-12:
                        raise ValueError(f"Invalid profile at x={x}, j={j}, t={time}")
                    fields["u", x].append(u)
                    fields["v", x].append(v)
            fields.update(wall_snapshot(walls, c, step, time))
            yield step, time, fields
            previous = step
        if next(profiles, None) is not None or next(walls, None) is not None:
            raise ValueError("Extra snapshot records")


def samples(c, y, window):
    if window is None:
        for step, time, fields in snapshots(c, y):
            yield dict(step=step, time=time), fields
        return
    start, end = window
    if not 1 <= start <= end <= c.samples:
        raise ValueError(f"Expected 1 <= START <= END <= {c.samples}")
    # Even a short window requires complete, synchronized case files.
    for step, time, fields in snapshots(c, y):
        if not start <= time <= end:
            continue
        if time == start:
            mean = fields
            first = step
        else:
            count = time - start + 1
            for key, values in fields.items():
                trace = mean[key]
                for i, value in enumerate(values):
                    trace[i] += (value - trace[i]) / count
        last = step
    yield (
        dict(
            first_step=first,
            last_step=last,
            first_time=start,
            last_time=end,
            sample_count=end - start + 1,
        ),
        mean,
    )


def scores(ref, c, y, fields):
    pressure = {"plateau": [], "floor": [], "roof": []}
    friction = {"plateau": [], "floor": []}
    for i in range(c.nx):
        x = c.x(i)
        side = "plateau" if x < 0 else "floor"
        # Dynamic pressure = 0.5 Pa. Retain the fluid-on-wall shear sign.
        pressure[side].append((x, 2 * fields["p_low"][i]))
        pressure["roof"].append((x, 2 * fields["p_high"][i]))
        friction[side].append((x, 2 * fields["shear_low"][i]))
    result = wall_scores(ref, SUPPORT, pressure, friction)
    for x in STATIONS:
        points = ref.profiles[x]
        covered = [p for p in points if SUPPORT.half_dy <= p.y <= 9 - SUPPORT.half_dy]
        result[f"profile_count_{x}"] = len(covered)
        result[f"profile_total_{x}"] = len(points)
        for axis in ("u", "v"):
            sample = sampler(list(zip(y, fields[axis, x], strict=True)))
            result[f"{axis}_rms_{x}"] = rms(
                [(getattr(p, axis), sample(p.y)) for p in covered]
            )
    if not all(math.isfinite(v) for v in result.values() if v is not None):
        raise ValueError("Nonfinite comparison result")
    return result


def compare(ref, directories, window=None):
    for directory in directories:
        try:
            case = metadata(directory)
            y = centres(case)
            mesh = {key: getattr(case, key) for key in META.split(",")}
            for clock, fields in samples(case, y, window):
                yield dict(
                    case=directory.name, **mesh, **clock, **scores(ref, case, y, fields)
                )
        except (ValueError, ArithmeticError, csv.Error) as exc:
            raise ValueError(f"{directory}: {exc}") from exc


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("measurements", type=Path)
    parser.add_argument("cases", nargs="+", type=Path)
    parser.add_argument(
        "--mean",
        nargs=2,
        type=int,
        metavar=("START", "END"),
        help="Average the inclusive window of integer-second snapshots",
    )
    args = parser.parse_args(argv)
    try:
        ref = backstep_reference.load(args.measurements)
        rows = list(compare(ref, args.cases, args.mean))
    except (OSError, ValueError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
