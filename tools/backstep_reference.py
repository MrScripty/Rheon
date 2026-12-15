"""Read Driver and Seegmiller's parallel-wall backward-facing step experiment.

TMR 2DBFS at https://tmbwg.github.io/turbmodels/backstep_val.html
Driver and Seegmiller, AIAA Journal 23 (1985), https://doi.org/10.2514/3.8890

Use --fetch NEW_DIRECTORY once under a trusted private parent directory.
Subsequent reads are offline. All coordinates are in step heights H from
the foot of the step. The upstream floor is at y=1, the roof at y=9.
U_ref is the centre-channel speed near x=-4.
"""

import argparse
from collections.abc import Mapping
from dataclasses import dataclass
import hashlib
from http.client import HTTPException
from itertools import pairwise
import math
from pathlib import Path
from types import MappingProxyType
from urllib.request import urlopen


RE_H = 36_000
REATTACHMENT = 6.26
REATTACHMENT_ERROR = 0.10
CP_SHIFT = -0.1141

_SOURCE = "https://tmbwg.github.io/turbmodels/Backstep_validation/"
_DIGEST = {
    "cf.exp.dat": "cd9b6434b7956bc58e859de6af654cd7f891e25303babf1dd8633d6c58f74276",
    "cp.expnew.dat": "2b3ec9f8d8025b958d6ddcf6767daaf3c93083d45ef350a8cf9c4b46f93a882a",
    "profiles.exp.dat": "23e8b44db52bfc36c66af6b743a4080c34f0165eb213a3db29c0914e12cf598d",
}
_LIMIT = 128 * 1024


@dataclass(frozen=True)
class Friction:
    """Signed lower-wall Cf and its absolute uncertainty. Reverse flow is negative."""

    x: float
    cf: float
    error: float


@dataclass(frozen=True)
class Pressure:
    """TMR shifted Cp and original Cp, both scaled by 0.5 rho U_ref²."""

    x: float
    cp: float
    cp_orig: float


@dataclass(frozen=True)
class ProfilePoint:
    """Means and signed fluctuation moments normalized by U_ref, U_ref² and U_ref³."""

    y: float
    u: float
    v: float
    uu: float
    vv: float
    uv: float
    uuu: float
    uvv: float
    vuu: float
    vvv: float


@dataclass(frozen=True)
class Reference:
    """Measured points in source order. Profiles are indexed by x/H."""

    friction: tuple[Friction, ...]
    bottom: tuple[Pressure, ...]
    top: tuple[Pressure, ...]
    profiles: Mapping[int, tuple[ProfilePoint, ...]]


def _table(data, header):
    lines = iter(data.decode("ascii").splitlines())
    first = next((s for s in lines if not s.startswith("#")), None)
    if first != "variables=" + header:
        raise ValueError(f"Expected TMR columns {header}")
    return lines


def _row(lines, width):
    fields = next(lines, "").split()
    if len(fields) != width:
        raise ValueError(f"Expected {width} TMR fields")
    row = tuple(map(float, fields))
    if not all(map(math.isfinite, row)):
        raise ValueError("Nonfinite TMR measurement")
    return row


def _end(lines):
    if next(lines, None) is not None:
        raise ValueError("Unexpected extra TMR rows")


def _friction(data):
    lines = _table(data, '"x","cf","error"')
    points = tuple(Friction(*_row(lines, 3)) for _ in range(20))
    _end(lines)
    if any(p.error <= 0 for p in points) or any(
        a.x >= b.x for a, b in pairwise(points)
    ):
        raise ValueError("Invalid Cf uncertainty or station order")
    # A small positive Cf in the corner also precedes a sign reversal.
    if not any(
        a.x < REATTACHMENT < b.x and a.cf < 0 < b.cf for a, b in pairwise(points)
    ):
        raise ValueError("Signed Cf does not bracket the reported reattachment")
    return points


def _pressures(data):
    lines = _table(data, '"x","cp","cp_orig"')

    def wall(name, count):
        if next(lines, "") != f'zone,t="{name} wall"':
            raise ValueError(f"Expected {name} wall Cp zone")
        points = tuple(Pressure(*_row(lines, 3)) for _ in range(count))
        if any(a.x >= b.x for a, b in pairwise(points)):
            raise ValueError(f"Non-increasing {name} Cp stations")
        # The printed decimals have one common offset. Allow only the
        # roundoff of converting and subtracting the two coefficients.
        if any(
            abs(p.cp - p.cp_orig - CP_SHIFT) > 2 * math.ulp(CP_SHIFT) for p in points
        ):
            raise ValueError(f"Incorrect {name} wall Cp shift")
        return points

    bottom = wall("bottom", 33)
    top = wall("top", 19)
    _end(lines)
    if bottom[-1].x != 37.5 or bottom[-1].cp != 0:
        raise ValueError("Expected the bottom wall Cp datum at x/H=37.5")
    return bottom, top


def _profiles(data):
    lines = _table(data, '"ID","y","u","v","uu","vv","uv","uuu","uvv","vuu","vvv"')
    profiles = {}
    for x in (-4, 1, 4, 6, 10):
        if next(lines, "") != f'zone,t="exp, x/H={x}"':
            raise ValueError(f"Expected profile at x/H={x}")
        points = []
        previous_y = 1 if x < 0 else 0
        for index in range(13 if x < 0 else 2, 30):
            number, y, u, v, uu, vv, uv, *third = _row(lines, 11)
            if number != index or not previous_y < y < 9:
                raise ValueError(f"Invalid profile ID or y/H at x/H={x}")
            if min(uu, vv) < 0 or abs(uv) > math.sqrt(uu) * math.sqrt(vv):
                raise ValueError(f"Invalid velocity covariance at x/H={x}")
            points.append(
                ProfilePoint(
                    y,
                    u,
                    v,
                    uu / 1000,
                    vv / 1000,
                    uv / 1000,
                    *(q / 10000 for q in third),
                )
            )
            previous_y = y
        profiles[x] = tuple(points)
    _end(lines)
    return MappingProxyType(profiles)


def _parse(files):
    bottom, top = _pressures(files["cp.expnew.dat"])
    return Reference(
        _friction(files["cf.exp.dat"]),
        bottom,
        top,
        _profiles(files["profiles.exp.dat"]),
    )


def _checked(name, stream):
    data = stream.read(_LIMIT + 1)
    if hashlib.sha256(data).hexdigest() != _DIGEST[name]:
        raise ValueError(f"{name} differs from the pinned TMR experiment (SHA-256)")
    return data


def load(directory: Path) -> Reference:
    """Verify and read all three local tables without network access."""
    directory = Path(directory).resolve(strict=True)
    files = {}
    for name in _DIGEST:
        path = (directory / name).resolve(strict=True)
        if not path.is_relative_to(directory) or not path.is_file():
            raise ValueError(f"Expected a regular file within the directory: {name}")
        with path.open("rb") as stream:
            files[name] = _checked(name, stream)
    return _parse(files)


def fetch(directory: Path) -> Reference:
    """Verify the complete experimental set before creating a private directory."""
    directory = Path(directory)
    if directory.exists():
        raise FileExistsError(f"Choose a new directory for --fetch: {directory}")
    files = {}
    for name in _DIGEST:
        with urlopen(_SOURCE + name, timeout=30) as stream:
            files[name] = _checked(name, stream)
    result = _parse(files)
    directory.mkdir(mode=0o700)
    for name, data in files.items():
        with (directory / name).open("xb") as dest:
            dest.write(data)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--fetch", action="store_true", help="Save to a new directory")
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    try:
        ref = fetch(args.directory) if args.fetch else load(args.directory)
    except (OSError, ValueError, HTTPException) as exc:
        parser.error(str(exc))
    print(f"Driver and Seegmiller, 0 deg, Re_H ~ {RE_H}")
    print(f"Reattachment x/H = {REATTACHMENT} +/- {REATTACHMENT_ERROR:.2f}")
    print(f"Cf {len(ref.friction)}, Cp bottom {len(ref.bottom)}, Cp top {len(ref.top)}")
    for x, points in ref.profiles.items():
        print(f"x/H = {x}, {len(points)} profile points")


if __name__ == "__main__":
    main()
