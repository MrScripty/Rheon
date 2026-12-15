"""Prepare the SST inlet from the first Schlatter and Örlü DNS station.

Fetch the two KTH tables once with --fetch NEW_DIRECTORY under a trusted
private directory. Offline usage is plate_feed.py DIRECTORY NY HEIGHT RE_L
> profile.csv. U_inf, reference length and density are one in SI units.
Only the station at Re_theta = 677.452 supplies data at x=0. A finite
height truncates the momentum thickness integral. The model estimate of
omega inherits uncertainty in the small freestream dissipation.
See plate_reference.md for the KTH sources and citation instructions.
"""

import argparse
from bisect import bisect_left, bisect_right
import csv
from dataclasses import dataclass
import hashlib
from http.client import HTTPException
from itertools import pairwise
import math
from pathlib import Path
import sys
from urllib.request import urlopen

import plate_reference as dns


_VELOCITY = "vel_0670_dns.prof"
_BUDGET = "bud_0670_dns_k.prof"
_DIGEST = {
    _VELOCITY: dns._DIGEST[_VELOCITY],
    _BUDGET: "49bc94f79d4d28d98c139579e0d785df032579f987b23dd2612438f48f206ecb",
}


@dataclass(frozen=True)
class Station:
    velocity: dns.Profile
    v_plus: tuple[float, ...]
    k_plus: tuple[float, ...]
    epsilon_plus: tuple[float, ...]


def _station(files):
    velocity = dns._profile(files[_VELOCITY])
    rows = [
        line
        for line in files[_VELOCITY].splitlines()
        if line.strip() and not line.startswith(b"%")
    ]
    # The KTH budget (Li and Schlatter, 2011) has an uncommented header.
    budget = files[_BUDGET].splitlines()[15:]
    v, k, epsilon = [], [], []
    for line, terms in zip(rows, budget, strict=True):
        speed = tuple(map(float, line.split()))
        rates = tuple(map(float, terms.split()))
        if (
            len(rates) != 9
            or rates[:2] != speed[:2]
            or not all(map(math.isfinite, rates))
        ):
            raise ValueError("Expected a matching KTH kinetic energy budget row")
        if rates[4] >= 0 or min(speed[3:6]) < 0:
            raise ValueError("Invalid KTH dissipation or RMS velocity")
        v.append(speed[13])
        k.append(0.5 * sum(rms**2 for rms in speed[3:6]))
        epsilon.append(-rates[4])
    return Station(velocity, tuple(v), tuple(k), tuple(epsilon))


def _checked(name, source):
    data = source.read(dns._LIMIT + 1)
    if hashlib.sha256(data).hexdigest() != _DIGEST[name]:
        raise ValueError(f"{name} differs from the pinned KTH DNS table (SHA-256)")
    return data


def load(directory: Path) -> Station:
    """Read only the two inlet tables, offline."""
    directory = directory.resolve(strict=True)
    files = {}
    for name in _DIGEST:
        path = (directory / name).resolve(strict=True)
        if not path.is_relative_to(directory) or not path.is_file():
            raise ValueError(f"Expected a regular file within the directory: {name}")
        with path.open("rb") as source:
            files[name] = _checked(name, source)
    return _station(files)


def fetch(directory: Path):
    """Check both tables before creating a new private directory."""
    if directory.exists():
        raise FileExistsError(f"Choose a new directory for --fetch: {directory}")
    files = {}
    for name in _DIGEST:
        with urlopen(dns._SOURCE + name, timeout=30) as source:
            files[name] = _checked(name, source)
    _station(files)
    directory.mkdir(mode=0o700)
    for name, data in files.items():
        with (directory / name).open("xb") as dest:
            dest.write(data)


def _positive(x):
    return math.isfinite(x) and x >= sys.float_info.min


def _mean(y, values, knots):
    """Integrate a wall-unit field exactly between successive linear knots."""
    width = knots[-1] - knots[0]
    return math.fsum(
        (b - a)
        / width
        * (dns._interpolate(a, y, values) + dns._interpolate(b, y, values))
        / 2
        for a, b in pairwise(knots)
    )


def profile(station: Station, ny: int, height: float, re_l: float):
    """Return uniform-cell means in SI, with V sampled on the upper face."""
    return [row[:4] + row[6:] for row in layers(station, ny, height, re_l, 0.0)]


def layers(station: Station, ny: int, height: float, re_l: float, growth: float):
    """Include physical slab bounds. Zero growth retains the uniform sampling."""
    if (
        not 4 <= ny <= 256
        or not _positive(height / ny)
        or not _positive(re_l)
        or not _positive(1 / re_l)
    ):
        raise ValueError(
            "Expected 4 <= NY <= 256 and positive normal spacing, Re_L and viscosity"
        )
    if not math.isfinite(growth) or growth < 0:
        raise ValueError("Expected finite nonnegative growth")
    try:
        denominator = math.expm1(growth)
    except OverflowError as exc:
        raise ValueError("Unrepresentable layer growth") from exc
    velocity = station.velocity
    y = velocity.y_plus
    u_tau = math.sqrt(velocity.cf / 2)
    top = height * u_tau * re_l
    if not _positive(top / ny) or top > y[-1]:
        raise ValueError("Plate height outside the DNS profile")
    rows = []
    lo = bottom = 0.0
    for j in range(ny):
        fraction = (j + 1) / ny
        if growth:
            fraction = math.expm1(growth * fraction) / denominator
        hi = top * fraction
        upper = height * fraction
        if not _positive(hi - lo) or not _positive(upper - bottom):
            raise ValueError(f"Unrepresentable width in layer {j}")
        knots = (lo, *y[bisect_right(y, lo) : bisect_left(y, hi)], hi)

        u = _mean(y, velocity.u_plus, knots) * u_tau
        v_high = dns._interpolate(hi, y, station.v_plus) * u_tau
        k = _mean(y, station.k_plus, knots) * u_tau**2
        epsilon = _mean(y, station.epsilon_plus, knots) * u_tau**4 * re_l
        if not _positive(u) or not math.isfinite(v_high) or not _positive(k):
            raise ValueError(f"Unrepresentable inlet velocity or k in layer {j}")
        # k vanishes at the wall. Form the SST destruction rate from means
        # so beta* k omega equals the slab's mean dissipation.
        omega = epsilon / (0.09 * k)
        if not _positive(omega):
            raise ValueError(f"Unrepresentable inlet omega in layer {j}")
        rows.append((ny, height, re_l, j, bottom, upper, u, v_high, k, omega))
        lo = hi
        bottom = upper
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--fetch", action="store_true")
    parser.add_argument("directory", type=Path)
    parser.add_argument("ny", type=int, nargs="?")
    parser.add_argument("height", type=float, nargs="?")
    parser.add_argument("re_l", type=float, nargs="?")
    args = parser.parse_args()
    try:
        if args.fetch:
            if args.ny is not None:
                parser.error("--fetch takes only a new directory")
            fetch(args.directory)
            return
        if args.re_l is None:
            parser.error("Expected DIRECTORY NY HEIGHT RE_L")
        rows = profile(load(args.directory), args.ny, args.height, args.re_l)
        writer = csv.writer(sys.stdout, lineterminator="\n")
        writer.writerow(("ny", "height", "re_l", "j", "u", "v_high", "k", "omega"))
        writer.writerows(rows)
    except (OSError, ValueError, HTTPException) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
