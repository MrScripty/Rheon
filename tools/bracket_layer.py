"""Isolate wall spacing in a ramped one-dimensional Stokes layer.

Each Y or Z face of the unit-cube bracket is treated as an infinite plate
in the same 0.1 m/s outer stream. Only the wet fraction and plate area
come from the bracket. This control omits pressure loads, corners, changing
clearance and variation in outer speed. It cannot predict bracket drag.
"""

import argparse
import csv
import io
import math

from bracket_patches import AREAS, translated_faces
from bracket_startup import inlet_speed, inlet_volume


RHO, MU = 1., .001
SPEED, RAMP = .1, .006
# The resolution sweep and its two-method chart import this baseline.
METHODS = ("planar", "full-cell")
SUPPORTED_METHODS = (*METHODS, "average")
MAX_COLUMN_EDGE = 2048  # synthetic wall-normal spacing only


def exact_impulse(time_s):
    """Shear impulse per unit area for a cubic ramp and subsequent hold.

    Superpose infinitesimal Stokes starts. The kernel for the cumulative
    impulse is 2 μ sqrt((t-s)/(π ν)) times the increment of outer speed.
    With r=t/R and q=s/R the integral contains q(1-q) sqrt(r-q).
    """
    if not 0 <= time_s <= 2 * RAMP:
        raise ValueError("Expected a time in the 12 ms bracket study")
    r = time_s / RAMP

    def primitive(x):
        return (2/3 * r * (1-r) * x**1.5 + 2/5 * (2*r-1) * x**2.5 - 2/7 * x**3.5)

    integral = primitive(r) - primitive(max(0., r-1))
    return 12 * MU * SPEED * math.sqrt(RAMP * RHO / (math.pi * MU)) * integral


class Column:
    """Unit-area reduction of the cut-wall and harmonic bulk viscosity rows.

    Tangential translation symmetry makes every pair of MAC samples equal.
    Each row (K,i,j,a,b) dissipates K (a u_i + b u_j)², and its transpose
    distributes the impulse to those same layers. The far end is free-slip.
    """

    def __init__(self, edge, wet, method, *, rho=RHO, mu=MU, initial=0.):
        if type(edge) is not int or not 8 <= edge <= MAX_COLUMN_EDGE or not 0 < wet <= 1:
            raise ValueError(f"Expected a column edge from 8 to {MAX_COLUMN_EDGE} and a wet fraction in (0,1]")
        if method not in SUPPORTED_METHODS or not all(math.isfinite(v) and v > 0 for v in (rho, mu)):
            raise ValueError("Expected a supported wall method, positive density and viscosity")
        if not math.isfinite(initial):
            raise ValueError("Expected a finite initial speed")
        h = 1 / edge
        n = edge // 2
        self.velocity = [initial] * n
        self.mass = [rho*h*wet] + [rho*h] * (n-1)
        # The cut layer owns f times the ordinary mass. The first bulk
        # strain uses the harmonic mean of the two wet volumes.
        self.bulk = [(mu/h * (2*wet/(1+wet) if i == 0 else 1.), i, i+1, 1., -1.)
                     for i in range(n-1)]
        self._wall_rows(wet, method, mu, h)

        # Bound the spectral radius of this reduced operator using absolute
        # row sums after symmetric mass scaling. The 3D solver also bounds
        # other strains, so its permitted step can be smaller.
        bound = [0.] * n
        for k, i, j, a, b in self.wall + self.bulk:
            x, y = abs(a)/math.sqrt(self.mass[i]), abs(b)/math.sqrt(self.mass[j])
            bound[i] += k*x*(x+y)
            bound[j] += k*y*(x+y)
        self.bound = max(bound)

    def _wall_rows(self, wet, method, mu, h):
        # Distances in grid units as in viscosity/cut/planar.rs. A nominal
        # cut centre inside the solid has zero geometric distance, but its
        # tangential speed still evolves with the corresponding wet mass.
        aligned = wet == 1.
        p = 0 if aligned else 1
        d1 = .5 if aligned else wet + .5
        if method == "full-cell" or (not aligned and not 1e-9 < wet < 1-1e-9):
            self.stencil = "full"
            self.distance = h*d1
            self.wall = [(mu/self.distance, p, p, 1., 0.)]
            return
        self.stencil = "extrapolation" if aligned else "blend"
        if method == "average":
            # The wet aperture spans [0,f] in grid units. Weight its mean
            # by f, or use the first full layer alone on an aligned wall.
            w = 0. if aligned else wet
            d0 = .5*w
        else:
            d0 = max(0., d1-1)
            w = 0. if aligned else 2*wet*(d1-d0)/(1+wet)
        self.distance = h*((1-w)*d1 + w*d0)
        k = mu/self.distance
        if method == "average":
            # Each extra strain vanishes for linear shear. Cancel the
            # second moments f²/3 and d1² + 1/12 of the two averages.
            ratio = w/(1+w)
            inner = k*(w*w/(1+w))
            correction = (d1*d1+1/12)/(d1*(d1+1)-1/12)
            outer = k*((1-w)*correction)
        else:
            ratio = d0
            inner = k*w*d0/d1
            outer = k*(1-w)*d1/(d1+1)
        self.wall = [
            (k, p, 0, 1-w, w),
            (outer, p, p+1, 1+d1, -d1),
        ]
        if w and ratio:
            self.wall.append((inner, 0, p, 1+ratio, -ratio))

    def traction(self):
        """Instantaneous wall shear in Pa, including curvature corrections."""
        u = self.velocity
        return math.fsum(k*(a*u[i] + b*u[j]) for k, i, j, a, b in self.wall)

    def step(self, dt, mean_change=0., end_change=0.):
        """Apply one explicit interval. Return shear in Pa and the wall and
        bulk dissipation per area in W/m², all at the viscous stage.
        """
        if not 0 < dt * self.bound <= 1:
            raise ValueError("Step exceeds the explicit column bound, increase --steps")
        u = [v + mean_change for v in self.velocity]
        force = [0.] * len(u)

        def apply(rows):
            total = loss = 0.
            for k, i, j, a, b in rows:
                speed = a*u[i] + b*u[j]
                reaction = k*speed
                force[i] += a*reaction
                force[j] += b*reaction
                total += (a+b)*reaction
                loss += speed*reaction
            return total, loss

        shear, wall = apply(self.wall)
        _, bulk = apply(self.bulk)
        self.velocity = [v + end_change - dt*drag/m for v, drag, m in
                         zip(self.velocity, force, self.mass)]
        return shear, wall, bulk


def schedule(steps):
    """Equal accepted intervals, with the ramp ending at a step boundary."""
    if type(steps) is not int or steps % 2 or not 2 <= steps <= 32768:
        raise ValueError("Use an even --steps from 2 to 32768 to split the two windows")
    dt = 2*RAMP / steps

    def interval(index):
        t = index * dt
        start = inlet_speed(t, SPEED, RAMP)
        mean = inlet_volume(t, dt, SPEED, RAMP) / dt
        end = inlet_speed((index+1)*dt, SPEED, RAMP)
        return dt, mean - start, end - start

    return map(interval, range(steps))


def case(edge, offset, method, steps, *, wet_from_edge=None):
    """The optional synthetic control fixes each plate's wet fraction as h changes."""
    source = edge if wet_from_edge is None else wet_from_edge
    if type(source) is not int or not 8 <= source <= 256:
        raise ValueError("Expected a bracket grid edge from 8 to 256. "
                         "Use --wet-from-edge for finer synthetic columns.")
    if (not isinstance(offset, (tuple, list)) or len(offset) != 3 or
            any(type(x) not in (int, float) or not -source < x < source for x in offset)):
        raise ValueError("Expected three finite offsets in cell units within the domain")
    faces = translated_faces(source, tuple(x/source for x in offset))
    columns = {}
    for (axis, sign), planes in faces.items():
        for level, name, _ in planes:
            space = level if sign < 0 else source - level
            if space < 1:
                raise ValueError("The bracket requires a full cell of exterior clearance")
            if axis == 0:
                continue  # Tangential shear has zero X component here.
            wet = space % 1 or 1.
            column = Column(edge, wet, method)
            if column.stencil != "full" and space < 2:
                raise ValueError("The planar model requires two full outer layers")
            columns[name] = wet, column
    clock = schedule(steps)
    for index, window in enumerate(("startup", "hold")):
        totals = {name: [0., 0., 0.] for name in columns}
        for _ in range(steps//2):
            interval = next(clock)
            for name, (_, column) in columns.items():
                values = column.step(*interval)
                for i, v in enumerate(values):
                    totals[name][i] += v * interval[0] / RAMP
        exact = (exact_impulse((index+1)*RAMP) - exact_impulse(index*RAMP))/RAMP
        shared = dict(edge=edge, offset_x_cells=offset[0], offset_y_cells=offset[1],
                      offset_z_cells=offset[2], method=method, steps=steps, window=window,
                      exact_shear_pa=exact)
        if wet_from_edge is not None:
            shared["synthetic_wet_edge"] = source
        sums = [0., 0., 0.]
        for name, (wet, column) in columns.items():
            area = AREAS[name]
            shear, wall, bulk = totals[name]
            for i, v in enumerate(totals[name]):
                sums[i] += area*v
            yield dict(shared, face=name, area_m2=area, wet_fraction=wet,
                       stencil=column.stencil, normal_distance_m=column.distance,
                       shear_pa=shear, viscous_x_n=area*shear,
                       wall_dissipation_w=area*wall, bulk_dissipation_w=area*bulk)
        area = math.fsum(AREAS[name] for name in columns)
        yield dict(shared, face="Total", area_m2=area, wet_fraction=None, stencil=None,
                   normal_distance_m=None, shear_pa=sums[0]/area, viscous_x_n=sums[0],
                   wall_dissipation_w=sums[1], bulk_dissipation_w=sums[2])


def study(edges=(96, 128), offsets=((0., 0., 0.),), method="planar", steps=12, as_csv=False,
          *, wet_from_edge=None):
    """Compare the product of grids and offsets with the first case."""
    baseline, rows = {}, []
    for edge in edges:
        for offset in offsets:
            for row in case(edge, offset, method, steps, wet_from_edge=wet_from_edge):
                key = row["window"], row["face"]
                force = row["viscous_x_n"]
                row["delta_viscous_x_n"] = force - baseline.setdefault(key, force)
                rows.append(row)
    if not rows:
        raise ValueError("Supply at least one grid and one offset")
    if as_csv:
        stream = io.StringIO()
        writer = csv.DictWriter(stream, fieldnames=rows[0].keys(), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
        return stream.getvalue().rstrip("\n")
    lines = [f"### Flat-plate control · {method} · {steps} steps",
             "Each face sees the same 0.1 m/s outer stream. The force includes "
             "only tangential shear. This model omits pressure, edges and flow redistribution.",
             "Δ compares time-averaged X force with the first case. Face labels use "
             "the original coordinates. Offsets move the solid in cell units."]
    if wet_from_edge is not None:
        lines.append(f"**Synthetic control.** The {wet_from_edge}³ grid supplies the wet "
                     "fractions and offset units at every spacing. The face positions "
                     "implied on other grids may be incompatible with one rigid bracket.")
    for r in rows:
        if r["face"] == rows[0]["face"]:
            shift = ", ".join(f"{r[f'offset_{d}_cells']:g}" for d in "xyz")
            grid = f"h = 1/{r['edge']} m" if wet_from_edge else f"{r['edge']}³"
            lines.extend(["", f"#### {grid} · ({shift}) · {r['window']} · analytical "
                          f"mean shear {1000*r['exact_shear_pa']:.5f} mPa", "",
                          "| Face | Area (m²) | Wet fraction | Distance (mm) | Shear (mPa) "
                          "| Force (mN) | Δ (mN) | Wall loss (mW) | Bulk loss (mW) |",
                          "|---|---:|---:|---:|---:|---:|---:|---:|---:|"])
        geometry = ("— | —" if r["face"] == "Total" else
                    f"{r['wet_fraction']:.5g} | {1000*r['normal_distance_m']:.5g}")
        quantities = ("shear_pa", "viscous_x_n", "delta_viscous_x_n",
                      "wall_dissipation_w", "bulk_dissipation_w")
        lines.append(f"| {r['face']} | {r['area_m2']:.5g} | {geometry} | "
                     + " | ".join(f"{1000*r[k]:.6g}" for k in quantities) + " |")
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("edges", type=int, nargs="*", metavar="EDGE", default=[96, 128])
    parser.add_argument("--method", choices=SUPPORTED_METHODS, default="planar")
    parser.add_argument("--steps", type=int, default=12, help="equal steps over 12 ms")
    parser.add_argument("--translate-cells", action="append", metavar="X,Y,Z",
                        help="repeat to compare offsets on each grid, default 0,0,0")
    parser.add_argument("--wet-from-edge", type=int, metavar="N",
                        help="synthetic control using wet fractions and offset units "
                             "from the N³ grid at all spacings")
    parser.add_argument("--csv", action="store_true", help="emit SI rows for both windows")
    args = parser.parse_args()
    try:
        offsets = [tuple(map(float, text.split(","))) for text in args.translate_cells or ["0,0,0"]]
        print(study(args.edges, offsets, args.method, args.steps, args.csv,
                    wet_from_edge=args.wet_from_edge))
    except ValueError as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
