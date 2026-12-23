"""Lee & Moser (2015) LM180 channel profiles in wall units.

Use python3 -B tools/channel_dns.py --fetch NEW_DIRECTORY once.
Subsequent loads read verified local files only. See channel_dns.md for
provenance, dimensions, sampling and the omitted centre plane.
"""

import argparse
from bisect import bisect_left
from dataclasses import dataclass
import hashlib
from http.client import HTTPException
import math
from pathlib import Path
from typing import NamedTuple
from urllib.request import urlopen


_SOURCE = (
    "https://raw.githubusercontent.com/chaos-polymtl/lethe/"
    "f9740391c459d3d2fc92d3c169d159e920fb1e1b/"
    "examples/incompressible-flow/3d-turbulent-channel-Re-180/reference/"
)
_MEAN = "LM_Channel_0180_mean_prof.dat"
_STRESS = "LM_Channel_0180_vel_fluc_prof.dat"
_DIGEST = {
    _MEAN: "a020248f04de754fa85ec6e22a94e0e57cfcb920fede39147dcb8aee420f2a65",
    _STRESS: "b27326b6e8638f741287f32f366b6f583c4ecb887578a36f3e27be36e9efacdf",
}
_LIMIT = 32 * 1024


class Sample(NamedTuple):
    """U/u_tau, then the three variances and signed covariance / u_tau²."""

    u: float
    uu: float
    vv: float
    ww: float
    uv: float


@dataclass(frozen=True)
class Reference:
    y: tuple[float, ...]
    samples: tuple[Sample, ...]
    # Header values for these specific profiles. Bulk uses the prescribed
    # mean and reported friction speed, avoiding spatial quadrature error.
    re_tau = 182.088
    bulk_plus = 1.0 / 0.0637309

    def at(self, y: float) -> Sample:
        """Interpolate at wall distance / half-height. Positive v points inward."""
        if not 0.0 <= y <= 1.0:
            raise ValueError("Expected wall distance / half-height in [0, 1]")
        i = bisect_left(self.y, y)
        if y == self.y[i]:
            return self.samples[i]
        f = (y - self.y[i - 1]) / (self.y[i] - self.y[i - 1])
        return Sample(
            *(
                a + f * (b - a)
                for a, b in zip(self.samples[i - 1], self.samples[i], strict=True)
            )
        )


def _checked(name, source):
    data = source.read(_LIMIT + 1)
    if hashlib.sha256(data).hexdigest() != _DIGEST[name]:
        raise ValueError(f"{name} differs from the pinned LM180 profile (SHA-256)")
    return data


def _rows(data):
    for line in data.splitlines():
        if line.strip() and not line.startswith(b"%"):
            yield tuple(map(float, line.split()))


def _profile(mean, stress):
    y, points = [], []
    for m, s in zip(_rows(mean), _rows(stress), strict=True):
        distance, wall_units, speed, _, _, _ = m
        _, _, uu, vv, ww, uv, _, _, energy = s
        if (
            not all(map(math.isfinite, m + s))
            or m[:2] != s[:2]
            or (y and distance <= y[-1])
            or not math.isclose(distance * Reference.re_tau, wall_units, abs_tol=0.0005)
            or not math.isclose((uu + vv + ww) / 2, energy, rel_tol=1e-12)
        ):
            raise ValueError("Inconsistent LM180 coordinates or stress columns")
        y.append(distance)
        points.append(Sample(speed, uu, vv, ww, uv))
    if len(points) != 96 or abs(y[0]) > 1e-14 or not 0.99 < y[-1] < 1:
        raise ValueError("Incomplete LM180 half-channel")
    # Remove roundoff at the no-slip wall. The centre is missing in these
    # files. Reflect even quantities and interpolate the odd uv to zero.
    y[0] = 0.0
    points[0] = Sample(0.0, 0.0, 0.0, 0.0, 0.0)
    y.append(1.0)
    points.append(points[-1]._replace(uv=0.0))
    return Reference(tuple(y), tuple(points))


def load(directory: Path) -> Reference:
    """Verify the pinned pair, including headers, before parsing either table."""
    directory = Path(directory)
    with (
        (directory / _MEAN).open("rb") as mean,
        (directory / _STRESS).open("rb") as stress,
    ):
        return _profile(_checked(_MEAN, mean), _checked(_STRESS, stress))


def fetch(directory: Path) -> Reference:
    """Download both profiles, verify their identity and save to a new directory."""
    directory = Path(directory)
    if directory.exists():
        raise FileExistsError(f"Choose a new directory for --fetch: {directory}")
    files = {}
    for name in _DIGEST:
        with urlopen(_SOURCE + name, timeout=30) as source:
            files[name] = _checked(name, source)
    ref = _profile(files[_MEAN], files[_STRESS])
    directory.mkdir()
    for name, contents in files.items():
        with (directory / name).open("xb") as dest:
            dest.write(contents)
    return ref


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument(
        "--fetch", action="store_true", help="Download to a new directory"
    )
    args = parser.parse_args()
    try:
        ref = fetch(args.directory) if args.fetch else load(args.directory)
    except (OSError, ValueError, HTTPException) as exc:
        parser.error(str(exc))
    print(f"Lee & Moser (2015) LM180  Re_tau={ref.re_tau}  U_bulk+={ref.bulk_plus:.7f}")


if __name__ == "__main__":
    main()
