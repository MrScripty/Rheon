"""Reference integrals for two full-span regions behind the TMR backward step.

Supplement the benchmark stations with five additional longitudinal positions
from Driver and Seegmiller, Table C.5, parallel walls. Read the supplied files
offline. --fetch adds the original table to an existing measurement directory.
"""

import argparse
from dataclasses import dataclass
from hashlib import sha256
from http.client import HTTPException
from itertools import pairwise
import math
from pathlib import Path
from urllib.request import urlopen

import backstep_reference
from backstep_compare import sampler
from backstep_inlet import slab_mean

FILE = "bakstp1.dat"
URL = "https://tmbwg.github.io/turbmodels/Bradshaw/d4/" + FILE
DIGEST = "6ed42554f99e1ba5b7b22284cdc0f368cf0683382e0e9bcc15728b350205d7e5"
LIMIT = 128 * 1024
STATIONS = (4, 5, 5.5, 6, 6.5, 7, 8, 10)
HEIGHTS = (0.1, 0.15, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0)
REGIONS = ((4, 6), (6, 10))


def _parallel(data, benchmark):
    """Read only the common lower step height of stations 10 through 17."""
    lines = iter(data.decode("ascii").splitlines())
    result = {}
    for station, x in enumerate(STATIONS, 10):
        heading = next(
            (
                line
                for line in lines
                if "CASE R.ST0" in line
                and line.rstrip().endswith(f"Station= {station}")
            ),
            None,
        )
        if (
            not heading
            or next(lines, "").split()[:2] != ["X/H=", f"{x:.1f}"]
            or "alpha=0 deg." not in next(lines, "")
        ):
            raise ValueError(f"Expected parallel-wall station at x/H={x}")
        for line in lines:
            if line.split() == "LR Y/H U/Ur V/Ur uu vv uv uuu uvv vuu vvv".split():
                break
        points = []
        for number, expected_y in enumerate(HEIGHTS, 2):
            values = list(map(float, next(lines, "").split()))
            if len(values) != 11 or not all(map(math.isfinite, values)):
                raise ValueError(f"Invalid profile at x/H={x}")
            index, y, u, v, uu, vv, uv, *third = values
            if (
                index != number
                or y != expected_y
                or min(uu, vv) < 0
                or uv * uv > uu * vv
            ):
                raise ValueError(f"Invalid height or moments at x/H={x}, row {number}")
            points.append(
                backstep_reference.ProfilePoint(
                    y,
                    u,
                    v,
                    uu / 1000,
                    vv / 1000,
                    uv / 1000,
                    *(t / 10000 for t in third),
                )
            )
        if (
            x in benchmark.profiles
            and tuple(points) != benchmark.profiles[x][: len(points)]
        ):
            raise ValueError(f"Original and benchmark profiles differ at x/H={x}")
        result[x] = tuple(points)
    return result


def load(directory: Path, *, fetch=False):
    ref = backstep_reference.load(directory)
    path = directory / FILE
    if fetch:
        with urlopen(URL, timeout=30) as stream:
            data = stream.read(LIMIT + 1)
    else:
        if (
            not path.resolve(strict=True).is_relative_to(directory.resolve())
            or not path.is_file()
        ):
            raise ValueError(f"Expected a local regular file for {FILE}")
        with path.open("rb") as stream:
            data = stream.read(LIMIT + 1)
    if sha256(data).hexdigest() != DIGEST:
        raise ValueError(f"{FILE} differs from the pinned experiment (SHA-256)")
    wake = Wake(ref, _parallel(data, ref))
    if fetch:
        with path.open("xb") as stream:
            stream.write(data)
    return wake


@dataclass(frozen=True)
class Wake:
    reference: backstep_reference.Reference
    profiles: dict

    def mean(self, a, b, y):
        """Compare with mean contributions per horizontal area at unit rho and Uref.

        Use the measured U,V product at each X station. Missing near-floor
        U only affects the independent continuity estimate. Wall pressure
        is a proxy, never a measured integral through the fluid.
        """
        if (a, b) not in REGIONS or not 0 < y <= 1:
            raise ValueError("Outside the two wake regions")
        cp = sampler([(p.x, p.cp) for p in self.reference.bottom])
        cf = sampler([(p.x, p.cf) for p in self.reference.friction])
        floor = [a, *(p.x for p in self.reference.friction if a < p.x < b), b]
        result = dict(
            observed_wall_pa=-0.5 * slab_mean(cf, floor),
            observed_floor_pressure_pa=0.5 * (cp(a) - cp(b)) * y / (b - a),
            observed_v=None,
            observed_advection_pa=None,
            observed_modeled_pa=None,
            observed_v_continuity=None,
            observed_v_flat=None,
            observed_v_slab_error=None,
        )
        low = HEIGHTS[0]
        if y < low:
            return result
        xs = [x for x in STATIONS if a <= x <= b]

        def field(x, key):
            return sampler([(p.y, getattr(p, key)) for p in self.profiles[x]])

        u = {x: field(x, "u") for x in xs}
        v = {x: field(x, "v") for x in xs}

        def mean(f):
            return slab_mean(f, xs)

        result["observed_v"] = mean(lambda x: v[x](y))
        result["observed_advection_pa"] = mean(lambda x: -u[x](y) * v[x](y))
        result["observed_modeled_pa"] = mean(lambda x: -field(x, "uv")(y))

        # Integral continuity under 2D incompressible flow. No assumption
        # at the wall enters the slab comparison from 0.1 H to y.
        def difference(h):
            return (u[a](h) - u[b](h)) / (b - a)

        heights = [low, *(h for h in HEIGHTS if low < h < y), y]
        upper = math.fsum(
            0.5 * (hi - lo) * (difference(lo) + difference(hi))
            for lo, hi in pairwise(heights)
        )
        gap = low * difference(low)
        result["observed_v_continuity"] = upper + gap / 2
        result["observed_v_flat"] = upper + gap
        result["observed_v_slab_error"] = (
            result["observed_v"] - mean(lambda x: v[x](low)) - upper
        )
        return result


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--fetch", action="store_true")
    args = parser.parse_args()
    try:
        wake = load(args.directory, fetch=args.fetch)
    except (OSError, ValueError, HTTPException) as exc:
        parser.error(str(exc))
    print(
        f"Verified {sum(map(len, wake.profiles.values()))} measurements at {len(wake.profiles)} stations"
    )


if __name__ == "__main__":
    main()
