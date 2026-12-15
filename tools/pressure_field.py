"""Check the completed bracket_pressure_balance_density_sweep Rust test log.

Use combined stdout and stderr with --nocapture. Compare manufactured cell
samples with a surface integral and an independent staggered reaction. Signed
errors in N are measured minus exact in XYZ order. Only unshifted grids enter
the spatial orders. These tests do not advance a flow or solve for pressure.
"""

import argparse
import csv
import json
import math
from pathlib import Path
import re


GRIDS = (32, 48, 64, 96, 128, 192, 256)
CASES = tuple((n, 0.) for n in GRIDS) + (
    (96, .72), (96, -.28), (128, .28), (128, -.72))
FIELDS = ("affine", "quadratic")
REGIONS = ("total", "refined", "mixed", "unrefined")
METHODS = ("cell", "linear", "quadratic", "applied")
HEADER = ("BALANCE", "n", "offset_x_cells", "field", "region", "patches",
          "area_m2", "quadratic_area_m2",
          *(f"{m}_{a}_n" for m in ("exact", *METHODS) for a in "xyz"))
TOL = 2e-11
AREA = 2*(.58*.21 + .37*.21) + 4*.58*.44


def pressure(field, x, y, z):
    p = 2. + 1.1*x - .43*y + .61*z
    if field == "affine":
        return p
    return p + .75*x*x - .55*y*y + .35*z*z + .23*x*y - .31*y*z + .47*x*z


def exact(field, shift_m):
    """Integrate each box's opposing faces with tensor Simpson quadrature.

    The two internal faces cancel on their common portion. The quadrature
    is exact for degree two on each rectangular face.
    """
    x = (.21 + shift_m, .79 + shift_m)
    short = (x[0], .42 + shift_m)
    boxes = ((x, (.21, .42), (.28, .72)), (short, (.42, .79), (.28, .72)))

    def nodes(interval):
        a, b = interval
        return ((a, 1), ((a+b)/2, 4), (b, 1))

    def pair(box, d):
        u, v = (d+1) % 3, (d+2) % 3
        p = [0.]*3
        terms = []
        for p[u], wu in nodes(box[u]):
            for p[v], wv in nodes(box[v]):
                for p[d], sign in zip(box[d], (1, -1)):
                    terms.append(sign*wu*wv*pressure(field, *p))
        return math.fsum(terms)*(box[u][1]-box[u][0])*(box[v][1]-box[v][0])/36

    return [math.fsum(pair(b, d) for b in boxes) for d in range(3)]


def overlap(interval, i):
    return max(0, min(interval[1], 100*(i+1)) - max(interval[0], 100*i))


class Bracket:
    """Work in integer hundredths of a cell so touching and blocked are exact."""

    def __init__(self, n, offset):
        self.n = n
        shift = round(100*offset)
        self.x = (21*n+shift, 79*n+shift)
        self.short_x = (self.x[0], 42*n+shift)
        self.y, self.z = (21*n, 79*n), (28*n, 72*n)
        self.low_y, self.high_y = (21*n, 42*n), (42*n, 79*n)
        self.boxes = ((self.x, self.low_y, self.z), (self.short_x, self.high_y, self.z))
        self.widths = [[tuple(overlap(b[d], i) for b in self.boxes)
                        for i in range(n)] for d in range(3)]

    def closed(self, d, k, areas):
        # Cross sections on opposite sides of the shared Y plane are
        # nested. Take their union without double counting.
        left = right = 0
        for box, area in zip(self.boxes, areas):
            lo, hi = box[d]
            if lo < k*100 <= hi:
                left += area
            if lo <= k*100 < hi:
                right += area
        return max(left, right) == 10000

    def buckets(self, d):
        # For an affine or quadratic field the normal pressure jump is
        # affine in both tangent coordinates. Use their average position
        # within each set of cells having identical box overlap.
        groups = {}
        for i, widths in enumerate(self.widths[d]):
            if any(widths):
                groups.setdefault(widths, []).append(i+.5)
        return [(w, len(cells), math.fsum(cells)/(self.n*len(cells)))
                for w, cells in groups.items()]

    def reaction(self, field):
        """Sum active-link pressure jumps minus the telescoping full cube.

        Full wet links cancel exactly. At a closed face, count the unused
        halves of adjacent wet cells separately from displaced solid volume.
        """
        n = self.n
        force, blocked, blocked_force = [], [], []
        for d in range(3):
            u, v = (d+1) % 3, (d+2) % 3
            p = [0.]*3
            terms, halves, losses = [], [], []
            for a, nu, p[u] in self.buckets(u):
                for b, nv, p[v] in self.buckets(v):
                    areas = (a[0]*b[0], a[1]*b[1])
                    if not any(areas):
                        continue
                    wet = [10**6 - areas[0]*w[0] - areas[1]*w[1] for w in self.widths[d]]
                    scale = nu*nv/(2*10**6*n**3)
                    for k in range(1, n):
                        both = wet[k-1] + wet[k]
                        if both == 2*10**6:
                            continue
                        p[d] = (k-.5)/n
                        low = pressure(field, *p)
                        p[d] = (k+.5)/n
                        high = pressure(field, *p)
                        slope = n*(high-low)
                        if self.closed(d, k, areas):
                            halves.append(scale*both)
                            losses.append(-scale*both*slope)
                            both = 0
                        terms.append(scale*(both-2*10**6)*slope)
            force.append(math.fsum(terms))
            blocked.append(math.fsum(halves))
            blocked_force.append(math.fsum(losses))
        return force, blocked, blocked_force

    def faces(self):
        # Normal axis, sign, plane, and bounds in cyclic tangent order.
        yield 0, -1, self.x[0], self.y, self.z
        yield 0, 1, self.x[1], self.low_y, self.z
        yield 0, 1, self.short_x[1], self.high_y, self.z
        yield 1, -1, self.y[0], self.z, self.x
        yield 1, 1, self.y[1], self.z, self.short_x
        yield 1, 1, self.low_y[1], self.z, (self.short_x[1], self.x[1])
        for sign, z in zip((-1, 1), self.z):
            for x, y, _ in self.boxes:
                yield 2, sign, z, x, y

    def surface(self, field):
        """Clip exposed rectangles to grid lines without mesh triangles."""
        n = self.n
        cell = [[] for _ in range(3)]
        linear = [[] for _ in range(3)]
        q = [0]*3
        center = [0.]*3
        for d, sign, plane, a, b in self.faces():
            u, v = (d+1) % 3, (d+2) % 3
            q[d] = (plane - int(sign < 0))//100
            center[d] = plane/(100*n)
            for q[u] in range(a[0]//100, (a[1]+99)//100):
                center[u] = midpoint(a, q[u], n)
                for q[v] in range(b[0]//100, (b[1]+99)//100):
                    center[v] = midpoint(b, q[v], n)
                    weight = -sign*overlap(a, q[u])*overlap(b, q[v])/(100*n)**2
                    point = [(k+.5)/n for k in q]
                    base = pressure(field, *point)
                    value = base
                    for i in range(3):
                        if point[i] == center[i]:
                            continue
                        first = self.widths[(i+1) % 3][q[(i+1) % 3]]
                        second = self.widths[(i+2) % 3][q[(i+2) % 3]]
                        areas = (first[0]*second[0], first[1]*second[1])
                        lo = q[i] - int(not self.closed(i, q[i], areas))
                        hi = q[i] + int(not self.closed(i, q[i]+1, areas))
                        if hi > lo:
                            point[i] = (lo+.5)/n
                            low = pressure(field, *point)
                            point[i] = (hi+.5)/n
                            high = pressure(field, *point)
                            point[i] = (q[i]+.5)/n
                            value += (center[i]-point[i])*n*(high-low)/(hi-lo)
                    cell[d].append(weight*base)
                    linear[d].append(weight*value)
        return [math.fsum(c) for c in cell], [math.fsum(c) for c in linear]


def midpoint(interval, i, n):
    return (max(interval[0], i*100) + min(interval[1], (i+1)*100))/(200*n)


def close(actual, expected, name):
    if not abs(actual-expected) <= TOL:
        raise ValueError(f"Incorrect {name}, got {actual}, expected {expected}")


def measurements(log):
    """Require a complete sweep, including Rust's success after its last row."""
    table = {}
    header = False
    finished = False
    for line in log.splitlines():
        if line.startswith("test result:"):
            if "FAILED" in line:
                raise ValueError("Failed Rust test")
            if header and re.match(r"test result: ok\. [1-9]\d* passed; 0 failed;", line):
                finished = True
        line = re.sub(r"^test bracket_pressure_balance_density_sweep \.\.\. ", "", line)
        if not line.startswith("BALANCE"):
            continue
        cells = next(csv.reader([line], strict=True))
        if not header:
            if tuple(cells) != HEADER:
                raise ValueError("Expected BALANCE header with pressure components in XYZ order")
            header = True
            continue
        if finished or len(cells) != len(HEADER) or cells[0] != "BALANCE" or cells[1] == "n":
            raise ValueError("Malformed or trailing BALANCE row")
        n, offset, field, region = key = (int(cells[1]), float(cells[2]), *cells[3:5])
        if (n, offset) not in CASES or field not in FIELDS or region not in REGIONS:
            raise ValueError(f"Unexpected case {key}")
        if key in table:
            raise ValueError(f"Repeated case {key}")
        patches = int(cells[5])
        data = [float(x) for x in cells[6:]]
        if not all(map(math.isfinite, data)):
            raise ValueError(f"Nonfinite measurement at {key}")
        area, coverage = data[:2]
        # Each of the 20 axis-aligned source triangles intersects at most
        # n² cells, and each patch occupies at most one Cartesian face.
        if not (0 < patches <= 20*n*n and 0 < area <= patches/(n*n) + TOL and coverage > 0):
            raise ValueError(f"Invalid patch count or area at {key}")
        close(coverage, area, f"quadratic coverage at {key}")
        # Strip eligibility requires a complete coplanar footprint.
        # Mixed refers to the number of contacts covering that footprint.
        if region in ("refined", "mixed"):
            close(area, round(area*n*n)/(n*n), f"wall strip footprint at {key}")
        table[key] = row = dict(patches=patches, area_m2=area, quadratic_area_m2=coverage)
        for i, m in enumerate(("exact", *METHODS)):
            vec = data[2+3*i:5+3*i]
            # Sum of absolute pressure coefficients is 6.8 Pa. The largest
            # first-order extrapolation over half a cell adds <0.2 Pa.
            if m != "exact" and math.hypot(*vec) > 7.*area + TOL:
                raise ValueError(f"Unphysical {m} force at {key}")
            row[m+"_n"] = vec
    if not finished:
        raise ValueError("Expected a completed successful Rust pressure sweep")
    for case in CASES:
        for field in FIELDS:
            for region in REGIONS:
                if (*case, field, region) not in table:
                    raise ValueError(f"Missing row at {case} {field} {region}")
    return table


def difference(a, b):
    return [x-y for x, y in zip(a, b, strict=True)]


def check_regions(rows, geometry, target, where):
    total, *parts = rows.values()
    close(total["area_m2"], AREA, f"bracket area at {where}")
    if total["patches"] != sum(r["patches"] for r in parts):
        raise ValueError(f"Patch counts do not partition the bracket at {where}")
    for key in ("area_m2", "quadratic_area_m2"):
        close(math.fsum(r[key] for r in parts), total[key], f"regional {key} at {where}")
    for region, row in rows.items():
        signature = (row["patches"], row["area_m2"], row["quadratic_area_m2"])
        if geometry.setdefault(region, signature) != signature:
            raise ValueError(f"Geometry changed between pressure fields at {where} {region}")
        for d in range(3):
            close(row["exact_n"][d], target[d], f"exact load at {where} {region}")
            if where[-1] == "affine":
                close(row["linear_n"][d], row["quadratic_n"][d],
                      f"affine reconstruction at {where} {region}")
    for m in METHODS:
        key = m+"_n"
        for d in range(3):
            close(math.fsum(r[key][d] for r in parts), total[key][d],
                  f"regional {key} at {where}")


def density_scan(field):
    """Evaluate the geometric reaction at every integer grid edge, 32–256.

    The stationary bracket has coordinates in hundredths of a metre.
    Incrementing the edge by 100 preserves the phase of *all* its faces.
    This is a geometry calculation at known pressure, with no time steps.
    """
    if field not in FIELDS:
        raise ValueError("Expected affine or quadratic pressure")
    target = exact(field, 0.)
    errors = {n: math.dist(Bracket(n, 0.).reaction(field)[0], target)
              for n in range(32, 257)}
    pairs = [(n, n+100) for n in errors if n+100 in errors]
    bands = []
    for lo in (32, 64, 128):
        sample = [errors[k] for k in range(lo, 2*lo)]
        rms = math.sqrt(math.fsum(e*e for e in sample)/len(sample))
        bands.append(dict(first=lo, last=2*lo-1, rms_n=rms, min_n=min(sample), max_n=max(sample)))
    return dict(field=field, applied_error_l2_n=[dict(n=n, error_n=v) for n, v in errors.items()],
                adjacent_increases=sum(errors[n+1] > errors[n] for n in range(32, 256)),
                matched_pairs=len(pairs), matched_decreases=sum(errors[j] < errors[i] for i, j in pairs),
                bands=bands)


def compare(table):
    cases = {}
    for n, offset in CASES:
        bracket = Bracket(n, offset)
        geometry = {}
        for field in FIELDS:
            key = n, offset, field
            rows = {g: table[n, offset, field, g].copy() for g in REGIONS}
            target = exact(field, offset/n)
            check_regions(rows, geometry, target, key)
            total = rows.pop("total")
            applied, blocked, blocked_force = bracket.reaction(field)
            cell, linear = bracket.surface(field)
            methods = {}
            for m, ref in zip(METHODS, (cell, linear, target, applied), strict=True):
                actual = total[m+"_n"]
                for d in range(3):
                    close(actual[d], ref[d], f"{m} {'xyz'[d]} force at {key}")
                error = difference(actual, target)
                norm = math.hypot(*error)
                methods[m] = dict(force_n=actual, error_n=error, error_l2_n=norm,
                                  relative_l2=norm/math.hypot(*target))
            remaining = difference(methods["applied"]["error_n"], blocked_force)
            if field == "affine":
                for residual in remaining:
                    close(residual, 0., f"affine blocked half-volume identity at {key}")
            for row in rows.values():
                row.pop("exact_n")
            cases[key] = dict(n=n, h_m=1/n, offset_x_cells=offset, field=field,
                              patches=total["patches"], area_m2=total["area_m2"],
                              quadratic_area_m2=total["quadratic_area_m2"],
                              exact_n=target, active_link_reaction_n=applied,
                              blocked_half_m3=blocked, blocked_half_force_n=blocked_force,
                              remaining_applied_error_n=remaining,
                              methods=methods, regions=rows)

    spatial = []
    for field in FIELDS:
        for a, b in zip(GRIDS, GRIDS[1:]):
            orders = {}
            for m in METHODS:
                lo, hi = (cases[n, 0., field]["methods"][m]["error_l2_n"] for n in (a, b))
                orders[m] = (math.log(lo/hi)/math.log(b/a)
                             if min(lo, hi) > math.sqrt(3)*TOL else None)
            spatial.append(dict(field=field, coarse_n=a, fine_n=b, order=orders))
    return dict(component_order="xyz", error="measured_minus_exact",
                cases=list(cases.values()), unshifted_spatial=spatial,
                geometric_scan=[density_scan(field) for field in FIELDS])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(compare(measurements(args.log.read_text(encoding="utf-8"))),
                         indent=2, allow_nan=False))
    except (OSError, ValueError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))
