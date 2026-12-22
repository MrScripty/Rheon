"""Pressure-independent stress comparison on the measured planar lattice.

For unit density the modeled mean stress has off-diagonal S = -uv
and yy minus xx equal to 2N = uu - vv. Take the Z curl of its
divergence, then move both derivatives to a compact test function.
This tests the interpolated point stresses. The split MAC operator
also depends on edge reconstruction and the velocities at each stage.
"""

from itertools import pairwise, product
import math

import graded_quadratic_study as frozen

# H = 1 m, rho = 1 kg/m³ throughout the pinned backward step experiment.
EXTENTS = ((1.5, 5.5), (1.5, 4), (2.5, 5.5))
BANDS = ((0.2, 0.8), (0.5, 1.5))
SOURCES = (("linear", "linear"), ("qcr2000", "qcr"))
# Three Gauss points integrate the quartic times a linear basis exactly.
_NODE = math.sqrt(3 / 5)
GAUSS = ((-_NODE, 5 / 9), (0, 8 / 9), (_NODE, 5 / 9))


def weights(coords):
    """Integrate each linear hat against f, f' and f'' on a graded axis."""
    if len(coords) < 2:
        raise ValueError("Empty integration interval")
    width = coords[-1] - coords[0]
    result = {x: [0.0] * 3 for x in coords}
    for a, b in pairwise(coords):
        if not a < b:
            raise ValueError("Expected increasing sample coordinates")
        for node, mass in GAUSS:
            r = (node + 1) / 2
            t = ((a - coords[0]) + (b - a) * r) / width
            # f = 30 t² (1-t)² / width has unit integral. Both f and its
            # first derivative vanish at both boundaries of the support.
            g = t * (1 - t)
            kernel = (g * g, 2 * g * (1 - 2 * t) / width, (2 - 12 * g) / width**2)
            factor = 15 * mass * (b - a) / width
            for x, hat in ((a, 1 - r), (b, r)):
                for k, value in enumerate(kernel):
                    result[x][k] += factor * hat * value
    return result


def curl(field, wx, wy):
    """Return weighted 2 Nxy, Sxx and -Syy in s⁻², with +Z out of plane."""
    normal, streamwise, vertical = [], [], []
    for x, (a, ax, axx) in wx.items():
        for y, (b, by, byy) in wy.items():
            n, s = field[x, y]
            normal.append(2 * n * ax * by)
            streamwise.append(s * axx * b)
            vertical.append(-s * a * byy)
    return tuple(map(math.fsum, (normal, streamwise, vertical)))


def variants(coords, lo, hi):
    """Include the full grid first, then omit one interior knot at a time."""
    group = [p for p in coords if lo <= p <= hi]
    if len(group) < 3 or (group[0], group[-1]) != (lo, hi):
        raise ValueError("Incomplete support for stress curl")
    yield weights(group)
    for omitted in group[1:-1]:
        yield weights([p for p in group if p != omitted])


def compare(fields, *, shear_only=False):
    """Compare each field and measurement on identically thinned grids."""
    for xs, ys in product(EXTENTS, BANDS):
        rules = list(
            product(variants(frozen.STATIONS, *xs), variants(frozen.HEIGHTS, *ys))
        )
        terms_by_source = {
            key: [curl(field, *w) for w in rules] for key, field in fields.items()
        }
        reference = [math.fsum(t) for t in terms_by_source["measured", "measured"]]
        for (state, law), terms in terms_by_source.items():
            values = [math.fsum(t) for t in terms]
            errors = [v - r for v, r in zip(values, reference, strict=True)]
            if not all(map(math.isfinite, (*values, *errors))):
                raise ValueError("Nonfinite stress curl")
            row = dict(
                x0=xs[0],
                x1=xs[1],
                y0=ys[0],
                y1=ys[1],
                state=state,
                law=law,
                normal_per_s2=terms[0][0],
                shear_x_per_s2=terms[0][1],
                shear_y_per_s2=terms[0][2],
                curl_per_s2=values[0],
                error_per_s2=errors[0],
                grids=len(rules),
                min_per_s2=min(values),
                max_per_s2=max(values),
                min_error_per_s2=min(errors),
                max_error_per_s2=max(errors),
            )
            if shear_only:
                # A normal difference was never recorded at these edges.
                # Report only the off-diagonal contribution.
                del row["normal_per_s2"]
                row["shear_curl_per_s2"] = row.pop("curl_per_s2")
                row["source"] = row.pop("law")
            yield row


def shear_windows(points, cases):
    """Test the actual applied shear and the sampled resolved transport."""
    groups = {}
    for row in points:
        x, y = row["x"], row["y"]
        if x not in frozen.STATIONS or y not in frozen.HEIGHTS:
            continue
        key = row["case"], row["end_s"]
        if row["start_s"] != row["end_s"] - 40:
            raise ValueError("Unexpected shear curl window")
        fields = groups.setdefault(key, {})
        for source, name in (
            ("measured", "measured_shear_pa"),
            ("applied", "modeled_pa"),
            ("combined", "combined_shear_pa"),
        ):
            state = "measured" if source == "measured" else row["law"]
            values = fields.setdefault((state, source), {})
            value = (0.0, row[name])
            if (x, y) in values and (source != "measured" or values[x, y] != value):
                raise ValueError("Duplicate or conflicting shear curl sample")
            values[x, y] = value
    lattice = set(product(frozen.STATIONS, frozen.HEIGHTS))
    expected = {("measured", "measured")}
    expected.update(product((law for law, _ in SOURCES), ("applied", "combined")))
    for case, end in product(cases, frozen.WINDOWS):
        fields = groups.pop((case, end), {})
        if fields.keys() != expected or any(
            v.keys() != lattice for v in fields.values()
        ):
            raise ValueError("Incomplete shear curl comparison")
        for row in compare(fields, shear_only=True):
            yield dict(case=case, start_s=end - 40, end_s=end, **row)
    if groups:
        raise ValueError("Unexpected shear curl case or window")


def windows(samples):
    """Use both stress predictions on both states at the same 119 locations."""
    for end in frozen.WINDOWS:
        fields = {}
        case = None
        for state, _ in SOURCES:
            rows = [r for r in samples[state] if r["end_s"] == end]
            if [(r["x"], r["y"]) for r in rows] != list(
                product(frozen.STATIONS, frozen.HEIGHTS)
            ):
                raise ValueError("Incomplete point stress lattice")
            case = rows[0]["case"] if case is None else case
            if any(r["case"] != case or r["start_s"] != end - 40 for r in rows):
                raise ValueError("Unmatched stress curl cases or windows")
            for law, prefix in (("measured", "measured"), *SOURCES):
                field = {
                    (r["x"], r["y"]): (r[prefix + "_n"], r[prefix + "_s"]) for r in rows
                }
                key = ("measured", law) if law == "measured" else (state, law)
                if fields.setdefault(key, field) != field:
                    raise ValueError("Inconsistent measured stresses")
        for row in compare(fields):
            yield dict(case=case, start_s=end - 40, end_s=end, **row)


def check_windows(rows, case):
    keys = [
        (
            r["case"],
            r["start_s"],
            r["end_s"],
            r["x0"],
            r["x1"],
            r["y0"],
            r["y1"],
            r["state"],
            r["law"],
        )
        for r in rows
    ]
    laws = [name for name, _ in SOURCES]
    pairs = [("measured", "measured"), *product(laws, repeat=2)]
    expected = [
        (case, t - 40, t, *x, *y, *pair)
        for t, x, y, pair in product(frozen.WINDOWS, EXTENTS, BANDS, pairs)
    ]
    if keys != expected:
        raise ValueError("Incomplete or unexpected stress curl comparison")
