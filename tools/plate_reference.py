"""Zero-pressure-gradient plate DNS by Schlatter and Örlü (2010).

Run python3 -B tools/plate_reference.py --fetch NEW_DIRECTORY once.
Use load(directory) for offline work. See plate_reference.md for units,
citations, the limits of the skin friction comparison and the TMR case.
"""

import argparse
from bisect import bisect_left, bisect_right
from dataclasses import dataclass
import hashlib
from http.client import HTTPException
from itertools import pairwise
import math
from pathlib import Path
from urllib.request import urlopen


_SOURCE = "https://www.mech.kth.se/~pschlatt/DATA/"
_DIGEST = {
    "vel_0670_dns.prof": "6b4e10e69bfdf36a8a72198def738cbc3fb1160181dbbccebdb54d7f9f9699e3",
    "vel_1000_dns.prof": "878a086a216df6e679fa08c99596f84e88969e037f1687c94dd98b99e965d095",
    "vel_1410_dns.prof": "1dd10580665958a0e9e721beab90fbc1fe5d326c88444104787127589f4b1bf5",
    "vel_2000_dns.prof": "d0f02fd984080eb43f698b072218f93c69ff716e05a3f0e48de0fd2c4902713d",
    "vel_2540_dns.prof": "aeb9a5b2bdb7e7e2f3537588604a3bd2f3ce2035748d8c14606dd7cff2cb82fa",
    "vel_3030_dns.prof": "4b42619130dc2fbb874c368834073f2a190f1b7bd3bf8599938877adc2a5947b",
    "vel_3270_dns.prof": "25b9dda48e0b09ec357c72927837616538eca089f51834731035e3198b864507",
    "vel_3630_dns.prof": "16b5a5fd9c9580784f360470744902a825e0bb0f0b0f78c4105c961e36929dc0",
    "vel_3970_dns.prof": "6cf6ac78725392e0164970f831aa3b55e105e83b68d9c672da9e98692611553c",
    "vel_4060_dns.prof": "f8daebe966ea30b59abeb4a24eaf85f2cb52beeec64024bc9e669aa72a473883",
}
_LIMIT = 128 * 1024


def _interpolate(x, xs, ys):
    if not xs or not xs[0] <= x <= xs[-1]:
        raise ValueError("Coordinate outside the tabulated range")
    i = bisect_left(xs, x)
    if x == xs[i]:
        return ys[i]
    f = (x - xs[i - 1]) / (xs[i] - xs[i - 1])
    return ys[i - 1] + f * (ys[i] - ys[i - 1])


@dataclass(frozen=True)
class Profile:
    """One station. Wall units use its own friction velocity and viscosity."""

    re_theta: float
    re_tau: float
    cf: float
    h12: float
    y_plus: tuple[float, ...]
    u_plus: tuple[float, ...]

    def at(self, y_plus: float) -> float:
        """Interpolate the mean U+ at a point."""
        return _interpolate(y_plus, self.y_plus, self.u_plus)

    def slab(self, lo_plus: float, hi_plus: float) -> float:
        """Average the piecewise linear U+ profile across a cell."""
        if not 0.0 <= lo_plus < hi_plus <= self.y_plus[-1]:
            raise ValueError("Expected a positive interval within the DNS profile")
        start = bisect_right(self.y_plus, lo_plus)
        end = bisect_left(self.y_plus, hi_plus)
        knots = (lo_plus, *self.y_plus[start:end], hi_plus)
        return math.fsum(
            (b - a) / (hi_plus - lo_plus) * (self.at(a) + self.at(b)) / 2.0
            for a, b in pairwise(knots)
        )


def cf_at(profiles: tuple[Profile, ...], re_theta: float) -> float:
    """Interpolate Cf linearly in Re_theta, using DNS station headers."""
    xs = tuple(p.re_theta for p in profiles)
    if any(a >= b for a, b in pairwise(xs)):
        raise ValueError("Expected DNS stations in increasing Re_theta order")
    return _interpolate(re_theta, xs, tuple(p.cf for p in profiles))


def karman_schoenherr(re_theta: float) -> float:
    """Return the theoretical Cf in the TMR 2DZP comparison interval."""
    if not 4000 < re_theta < 13000:
        raise ValueError("TMR 2DZP comparison requires 4000 < Re_theta < 13000")
    log = math.log10(re_theta)
    return 1.0 / (17.08 * log**2 + 25.11 * log + 6.012)


def _checked(name, stream):
    data = stream.read(_LIMIT + 1)
    if hashlib.sha256(data).hexdigest() != _DIGEST[name]:
        raise ValueError(f"{name} differs from the pinned KTH DNS profile (SHA-256)")
    return data


def _profile(data):
    # These five integral quantities distinguish the actual station
    # from its nominal filename and set both inner and outer coordinates.
    headers = {}
    lines = data.decode("ascii").splitlines()
    for line in lines:
        if line.startswith("%") and "=" in line:
            key, value = line[1:].split("=", 1)
            headers[key.strip()] = float(value)
    fields = (r"Re_{\theta}", r"Re_{\delta^*}", r"Re_{\tau}", "H_{12}", "c_f")
    if headers.keys() != set(fields) or not all(
        math.isfinite(x) and x > 0 for x in headers.values()
    ):
        raise ValueError("Invalid KTH DNS integral quantities")
    re_theta, re_delta, re_tau, h12, cf = (headers[key] for key in fields)
    # Account for rounding each header value to the printed precision.
    if abs(re_delta - h12 * re_theta) > 5e-4 * (1 + h12) + 5e-7 * re_theta:
        raise ValueError("Inconsistent KTH DNS shape factor")

    y, u = [], []
    for line in lines:
        if line.startswith("%") or not line.strip():
            continue
        row = tuple(map(float, line.split()))
        if len(row) != 17 or not all(map(math.isfinite, row)):
            raise ValueError("Invalid KTH DNS profile row")
        ratio, distance, speed = row[:3]
        rounding = 5e-8 * (1.0 + re_tau) + 5e-5 * abs(ratio)
        if (
            abs(ratio * re_tau - distance) > rounding
            or (y and distance <= y[-1])
            or speed < 0
        ):
            raise ValueError("Inconsistent KTH DNS coordinates or mean speed")
        y.append(distance)
        u.append(speed)
    if (
        len(y) != 513
        or y[0] != 0
        or u[0] != 0
        or y[-1] <= re_tau
        or not math.isclose(math.sqrt(cf / 2.0) * u[-1], 1.0, rel_tol=1e-6)
    ):
        raise ValueError("Expected the complete KTH DNS wall to freestream profile")
    return Profile(re_theta, re_tau, cf, h12, tuple(y), tuple(u))


def _profiles(files):
    result = tuple(_profile(files[name]) for name in _DIGEST)
    if any(a.re_theta >= b.re_theta for a, b in pairwise(result)):
        raise ValueError("Non-increasing KTH DNS stations")
    return result


def load(directory: Path) -> tuple[Profile, ...]:
    """Verify the ten local tables against their pinned hashes offline."""
    directory = Path(directory).resolve(strict=True)
    files = {}
    for name in _DIGEST:
        path = (directory / name).resolve(strict=True)
        if not path.is_relative_to(directory) or not path.is_file():
            raise ValueError(
                f"Expected a regular DNS file within the directory: {name}"
            )
        with path.open("rb") as source:
            files[name] = _checked(name, source)
    return _profiles(files)


def fetch(directory: Path) -> tuple[Profile, ...]:
    """Verify the complete KTH set before saving to a new private directory."""
    directory = Path(directory)
    if directory.exists():
        raise FileExistsError(f"Choose a new directory for --fetch: {directory}")
    files = {}
    for name in _DIGEST:
        with urlopen(_SOURCE + name, timeout=30) as source:
            files[name] = _checked(name, source)
    result = _profiles(files)
    directory.mkdir(mode=0o700)
    for name, data in files.items():
        with (directory / name).open("xb") as dest:
            dest.write(data)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--fetch", action="store_true", help="Save to a new directory")
    args = parser.parse_args()
    try:
        profiles = fetch(args.directory) if args.fetch else load(args.directory)
    except (OSError, ValueError, HTTPException) as exc:
        parser.error(str(exc))
    print("Schlatter and Örlü (2010) DNS")
    print("Re_theta  Re_tau  Cf  H12")
    for p in profiles:
        print(p.re_theta, p.re_tau, p.cf, p.h12)


if __name__ == "__main__":
    main()
