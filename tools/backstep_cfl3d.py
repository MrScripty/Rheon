"""Read TMR's quasi-steady CFL3D SSTm backward-facing step results at Re_H=36,000.

https://tmbwg.github.io/turbmodels/backstep_val_sst.html

Use --fetch NEW_DIRECTORY once under a trusted private parent. Subsequent
loads are offline. These are sample CFD results with discretization error.
Coordinates are in step heights. U_ref is the centre-channel speed near
x/H=-4. The tables already shift Cp to approximately zero near x/H=40.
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


UV_UPSTREAM_X = -3.953960419
_SOURCE = "https://tmbwg.github.io/turbmodels/Backstep_validation/"
_CF = "backstep_cfl3d_cf_sst.dat"
_CP = "backstep_cfl3d_cp_sst.dat"
_U = "backstep_cfl3d_vel_sst.dat"
_UV = "backstep_cfl3d_uv_sst.dat"
_DIGEST = {
    _CF: "04709a5572afd5d8141af11082ed0e36abef00b4aed574ea4cef4244cb4c7a5c",
    _CP: "68ba584341f16272ec4f1d4f6718a4f3f11556f7faaefdd6fafe9d98f31fcb4b",
    _U: "1821b9964cb2edd923035ccb4c3eed3be260ac7e73aeaef3902efe9ce160503f",
    _UV: "ae788727d9dd5c6c1072718dc6edba43879d17569436d1de534d9cd0102de185",
}
_LIMIT = 128 * 1024
Curve = tuple[tuple[float, float], ...]


@dataclass(frozen=True)
class Cfl3d:
    """Lower-wall (x, coefficient) and profiles of (y, normalized value).

    Cp retains both samples at -4, 0 and 8 in file order, first ending
    the left interval, then starting the right one. Avoid interpolating
    across the step at zero. No vertical-wall profile is tabulated.
    U/U_ref and signed u'v'/U_ref² use nominal integer x keys. The -4
    stress extraction is at UV_UPSTREAM_X and excludes both endpoints.
    """

    cf: Curve
    cp: Curve
    u: Mapping[int, Curve]
    uv: Mapping[int, Curve]


def _table(data, header):
    lines = iter(data.decode("ascii").splitlines())
    if next((s for s in lines if not s.startswith("#")), None) != header:
        raise ValueError(f"Expected CFL3D header {header}")
    return lines


def _row(line, width):
    values = tuple(map(float, line.split()))
    if len(values) != width or not all(map(math.isfinite, values)):
        raise ValueError(f"Expected {width} finite CFL3D values")
    return values


def _walls(files):
    cf = tuple(_row(s, 2) for s in _table(files[_CF], 'variables="x","cf"'))
    cp = tuple(_row(s, 2) for s in _table(files[_CP], 'variables="x","cp"'))
    if len(cf) != 860 or any(a[0] >= b[0] for a, b in pairwise(cf)):
        raise ValueError("Invalid CFL3D Cf stations")
    # Cf omits the endpoints of each of the four tabulated intervals.
    ends = (-130, -4, -4, 0, 0, 8, 8, 50)
    if (
        tuple(x for x, _ in cp if x in ends) != ends
        or any(a[0] > b[0] for a, b in pairwise(cp))
        or [x for x, _ in cp if x not in ends] != [x for x, _ in cf]
    ):
        raise ValueError("Invalid CFL3D Cp endpoints or stations")
    return cf, cp


def _profiles(data, stress):
    field = "u'v'/(Uref^2)" if stress else "u/Uref"
    lines = _table(data, f'VARIABLES = "x/H","y/H","{field}"')
    profiles = {}
    for x in (-4, 1, 4, 6, 10):
        approximate = stress and x == -4
        label = "approx -4" if approximate else str(x)
        if next(lines, "") != f'ZONE T="x/H={label}"':
            raise ValueError(f"Expected CFL3D station {label}")
        count = 257 if x < 0 else 449
        if approximate:
            count = 256
        points = []
        for _ in range(count):
            actual, y, value = _row(next(lines, ""), 3)
            if actual != (UV_UPSTREAM_X if approximate else x):
                raise ValueError(f"Incorrect CFL3D x/H at station {label}")
            # TMR plots upvp-4sst-CF.jpg and upvpall_sst-CF.jpg show
            # 1000 u'v'/U_ref². The file header omits that factor.
            points.append((y, value / 1000 if stress else value))
        lo, hi = points[0][0], points[-1][0]
        floor = 1 if x < 0 else 0
        if (
            any(a[0] >= b[0] for a, b in pairwise(points))
            or (approximate and not floor < lo < hi < 9)
            or (not approximate and (lo, hi) != (floor, 9))
        ):
            raise ValueError(f"Invalid CFL3D y/H at station {label}")
        # Keep the supplied nonzero endpoint velocities at x/H=-4.
        profiles[x] = tuple(points)
    if next(lines, None) is not None:
        raise ValueError("Unexpected trailing CFL3D profile data")
    return MappingProxyType(profiles)


def _parse(files):
    cf, cp = _walls(files)
    return Cfl3d(cf, cp, _profiles(files[_U], False), _profiles(files[_UV], True))


def _checked(name, stream):
    data = stream.read(_LIMIT + 1)
    if hashlib.sha256(data).hexdigest() != _DIGEST[name]:
        raise ValueError(f"{name} differs from the pinned CFL3D data (SHA-256)")
    return data


def load(directory: Path) -> Cfl3d:
    """Read four local, digest-checked tables without accessing the network."""
    directory = Path(directory).resolve(strict=True)
    files = {}
    for name in _DIGEST:
        path = (directory / name).resolve(strict=True)
        if not path.is_relative_to(directory) or not path.is_file():
            raise ValueError(f"Expected a regular file within the directory: {name}")
        with path.open("rb") as stream:
            files[name] = _checked(name, stream)
    return _parse(files)


def fetch(directory: Path) -> Cfl3d:
    """Check all four tables before creating a new private directory."""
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
    print(f"CFL3D SSTm lower wall, {len(ref.cf)} Cf, {len(ref.cp)} Cp samples")
    for x in ref.u:
        uv_x = UV_UPSTREAM_X if x == -4 else x
        print(f"U at {x}H ({len(ref.u[x])}), u'v' at {uv_x}H ({len(ref.uv[x])})")


if __name__ == "__main__":
    main()
