"""Estimate distances between the pinned Schlatter and Örlü DNS profiles.

The tables give thickness Reynolds numbers, without x coordinates. For a
steady incompressible planar layer with constant U_inf and a fixed top,
continuity gives dRe_delta*/dRe_x = V_top/U_inf. As a sensitivity check
the zero-pressure-gradient momentum integral gives dRe_theta/dRe_x ≈ Cf/2.
Both offsets start at the first profile and inherit interpolation uncertainty.
"""

from bisect import bisect_left, bisect_right
from dataclasses import dataclass
from itertools import pairwise
import math
from pathlib import Path

import plate_reference as dns


@dataclass(frozen=True)
class Station:
    """DNS samples for U_inf = 1 m/s and two estimated offsets in Re_x."""

    profile: dns.Profile
    rex: float
    rex_cf: float
    v_edge: float
    _v: tuple[float, ...]
    _k: tuple[float, ...]

    def v_at(self, y_plus: float) -> float:
        """Mean wall-normal velocity in m/s at a face."""
        return dns._interpolate(y_plus, self.profile.y_plus, self._v)

    def k_slab(self, lo_plus: float, hi_plus: float) -> float:
        """Average the piecewise linear nodal k across a cell in m²/s²."""
        y = self.profile.y_plus
        if not 0 <= lo_plus < hi_plus <= y[-1]:
            raise ValueError("Expected a positive interval within the DNS profile")
        start, end = bisect_right(y, lo_plus), bisect_left(y, hi_plus)
        knots = (lo_plus, *y[start:end], hi_plus)
        values = (
            dns._interpolate(lo_plus, y, self._k),
            *self._k[start:end],
            dns._interpolate(hi_plus, y, self._k),
        )
        return math.fsum(
            (b - a) / (hi_plus - lo_plus) * (ka + kb) / 2
            for (a, b), (ka, kb) in zip(pairwise(knots), pairwise(values), strict=True)
        )


def _offset(growth, rate_a, rate_b):
    # Integrate 1/rate with rate linear in the thickness Reynolds number.
    if rate_a == rate_b:
        return growth / rate_a
    change = rate_b - rate_a
    return growth * math.log1p(change / rate_a) / change


def _samples(data, profile):
    # _profiles already checked all headers, coordinates and 17-column rows.
    u_tau = math.sqrt(profile.cf / 2)
    v_plus, k = [], []
    for line in data.splitlines():
        if line.startswith(b"%"):
            key, _, value = line[1:].partition(b"=")
            if key.strip() == rb"Re_{\delta^*}":
                re_delta = float(value)
        elif line.strip():
            row = line.split()
            rms = tuple(map(float, row[3:6]))
            if min(rms) < 0:
                raise ValueError("Negative KTH DNS RMS velocity")
            k.append(0.5 * sum((r * u_tau) ** 2 for r in rms))
            v_plus.append(float(row[13]))
    # Use the velocity ratio directly to keep Cf out of the mass balance.
    v_edge = v_plus[-1] / profile.u_plus[-1]
    if v_edge <= 0:
        raise ValueError("Expected positive KTH DNS top velocity")
    return re_delta, v_edge, tuple(v * u_tau for v in v_plus), tuple(k)


def load(directory: Path) -> tuple[Station, ...]:
    """Read the pinned profiles offline, including the inlet at Re_x = 0."""
    directory = Path(directory).resolve(strict=True)
    files = {}
    for name in dns._DIGEST:
        path = (directory / name).resolve(strict=True)
        if not path.is_relative_to(directory) or not path.is_file():
            raise ValueError(
                f"Expected a regular DNS file within the directory: {name}"
            )
        with path.open("rb") as source:
            files[name] = dns._checked(name, source)
    profiles = dns._profiles(files)
    top = profiles[0].y_plus[-1] * profiles[0].u_plus[-1]
    stations = []
    rex = rex_cf = 0.0
    last_delta = 0.0
    for name, profile in zip(dns._DIGEST, profiles, strict=True):
        if not math.isclose(profile.y_plus[-1] * profile.u_plus[-1], top, rel_tol=1e-7):
            raise ValueError("Expected a common KTH DNS top height")
        re_delta, v_edge, v, k = _samples(files[name], profile)
        if stations:
            previous = stations[-1]
            if re_delta <= last_delta:
                raise ValueError("Expected increasing KTH DNS displacement thickness")
            rex += _offset(re_delta - last_delta, previous.v_edge, v_edge)
            rex_cf += _offset(
                profile.re_theta - previous.profile.re_theta,
                previous.profile.cf / 2,
                profile.cf / 2,
            )
        stations.append(Station(profile, rex, rex_cf, v_edge, v, k))
        last_delta = re_delta
    return tuple(stations)
