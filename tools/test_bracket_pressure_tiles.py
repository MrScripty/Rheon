"""Independent clipped rectangles with signed, time-varying pressure and shear."""

import csv
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from bracket_depth import check_distance
from bracket_pressure_tiles import BALANCE, HEADER, REGIONS, UNITS, compare, inputs, integrate
from bracket_response import LEDGER, OPEN
from test_bracket_patches import geometry


def fixture(folder, n, scale=1., middle=.0075, *, tip=False, outer=None, minimum=None):
    """Unequal hold intervals have mean amplitude 4 rather than 2."""
    folder.mkdir()
    strips = (3072 if tip else 256) // n
    depth = .015625
    method = f"edge-strip-forced@{depth}"
    if outer:
        method += f"#core=tip#outer={outer}"
    if minimum:
        method += f"#first={minimum}"
    data = dict(patches=[(*HEADER, "wall_strips")], units=[UNITS], balance=[BALANCE],
                history=[(*OPEN, "wall_strips")], budget=[LEDGER])
    surfaces = list(geometry(n, (0., 0., 0.)))
    areas = {g: [] for g in REGIONS}
    pressure, shear = dict.fromkeys(REGIONS, 0.), 0.
    factors = []
    for i, (axis, plane, cell, xyz, vector) in enumerate(surfaces):
        area = math.hypot(*vector)
        normal = [x/area for x in vector]
        ijk = [cell // n**d % n for d in range(3)]
        resolution = strips
        if tip:
            # 4×3 complete cells at the tip have 9 Y and 8 Z links. The
            # last row is in a clipped tile at both 96 and 128 cells/m.
            # Three Y links and two Z links touch that row.
            y = int(.42*n)-1-ijk[1]
            z = abs(ijk[2]-n//2)
            shares = [0., 0., 0.]
            if (axis, plane) == (0, .79) and 0 <= y < 4 and z <= 1:
                shares = [0., .5 if y in (0, 3) else 1., .5 if z else 1.]
                if outer and y <= 1:
                    resolution = outer
        else:
            u, v = [index // (n//32) for d, index in enumerate(ijk) if d != axis]
            # Only the first upstream tile and a cap tile stay fully refined.
            # One partially covered child knocks out its entire parent tile.
            upstream = axis == 0 and plane < 0 and v == 12
            columns = {32: (10, 11), 64: (10, 11, 12), 128: (11, 12)}
            full = (axis, plane, u, v) == (2, -.28, 9, 9) or upstream and u in columns[n]
            mixed = full and axis == 0 and u == 11 and n == 64 and ijk[1:] == [22, 24]
            share = .5 if mixed else float(full)
            shares = [share if d != axis else 0. for d in range(3)]
        full = sum(shares) == 2.
        mixed = any(shares) and not full
        label = "strip-partial" if mixed else "strip" if full else "full"
        group = "mixed" if mixed else "refined" if full else "unrefined"
        sample = ijk.copy()
        sample[axis] += int(normal[axis])
        anchor = normal[axis]*((sample[axis]+.5)/n - xyz[axis])
        wet = abs(xyz[axis] - (ijk[axis]+int(plane > 0))/n)
        length = min(wet, depth)
        # All planes in these fixtures cut the first parent.
        count = max(minimum or 1, math.floor(length*n*resolution+.5))
        distance = length / (2*count) if full else anchor
        data["units"].append([.012, i, cell, *xyz, *normal, area, 0., 0., 0., 0., *sample,
                              distance, 0., 0., anchor, label, "", *shares, strips])
        p = {(0, -.21): 1., (0, .79): 2.}.get((axis, plane), 0.)
        s = {(1, .42): -1., (2, -.28): 2.}.get((axis, plane), 0.)
        factors.append((p, s))
        areas[group].append(area)
        pressure[group] -= p*vector[0]
        shear += s*area

    previous = speed = 0.
    for step, (time, amplitude) in enumerate([(.006, 100.), (middle, -2.), (.012, 6.)], 1):
        dt = time-previous
        a = amplitude*scale
        for i, ((_, _, cell, xyz, vector), (p, s)) in enumerate(zip(surfaces, factors, strict=True)):
            data["patches"].append([step, time, dt, i, cell, *xyz, *vector, a*p, 0., a*s, 0., 0., strips])
        force, viscous = a*sum(pressure.values()), a*shear
        inlet = .003 if step == 1 else dt
        data["history"].append([step, time, dt, force, viscous, inlet, inlet, 0., 0, strips])
        prescribed = (1.-speed)/(2*n)
        advected = (force+viscous)*dt-prescribed
        b = dict.fromkeys(LEDGER, 0.)
        b.update(step=step, time_s=time, dt_s=dt, target_m_s=1., ramp_s=.006, wall_strips=strips,
                 integrated=1, inlet_start_m_s=speed, inlet_end_m_s=1., pressure_x_n=force,
                 viscous_x_n=viscous, solid_pressure_x_ns=dt*force, solid_viscosity_x_ns=dt*viscous,
                 prescribed_change_x_ns=prescribed, transport_x_ns=advected, dual_exterior_x_ns=advected)
        data["budget"].append([b[k] for k in LEDGER])
        r = dict.fromkeys(BALANCE, 0.)
        r.update(step=step, time_s=time, dt_s=dt, edge=n, wall_method=method,
                 wall_strips=strips, patches=len(surfaces), force_n=force, transport_x_n=force)
        for g in ("total", *REGIONS):
            r[g+"_patches"] = len(surfaces) if g == "total" else len(areas[g])
            r[g+"_area_m2"] = 1.4198 if g == "total" else math.fsum(areas[g])
            for term in ("linear", "quadratic", "applied"):
                r[f"{g}_{term}_x_n"] = force if g == "total" else a*pressure[g]
        data["balance"].append([r[k] for k in BALANCE])
        previous, speed = time, 1.
    for name, rows in data.items():
        with (folder/(name+".csv")).open("w", newline="") as stream:
            csv.writer(stream).writerows(rows)
    return folder


class PressureTileTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.folder = Path(directory.name)
        self.coarse = fixture(self.folder/"32", 32)

    def test_common_intersection_signed_changes_and_partial_child(self):
        fine = fixture(self.folder/"64", 64, scale=2.)
        result = compare([self.coarse, fine], include_tiles=True)
        groups = result["faces"]["Total"]
        self.assertEqual(groups["interior"]["tiles"], 2)
        self.assertEqual(groups["interior"]["area_m2"], 2/1024)
        self.assertAlmostEqual(groups["transition"]["area_m2"], 1.4198-2/1024)
        delta = groups["total"]["changes"][0]
        self.assertAlmostEqual(delta["delta_pressure_x_n"], 4*(.2552-2*.0924))
        self.assertAlmostEqual(delta["sum_abs_delta_pressure_x_n"], 4*(.2552+2*.0924))
        self.assertAlmostEqual(delta["delta_shear_x_n"], 4*(2*.1995-.1628))
        self.assertAlmostEqual(groups["interior"]["changes"][0]["delta_drag_x_n"], 12/1024)
        downstream = result["faces"]["+X 0.79"]["total"]["means"][0]
        self.assertAlmostEqual(downstream["mean_pressure_x_n"], -8*.0924)
        upstream = {(r["edge"], r["tile_u"]): r for r in result["tiles"]
                    if r["tile_v"] == 12 and r["face"] == "−X 0.21"}
        self.assertTrue(upstream[32, 11]["fully_refined"])
        self.assertEqual(upstream[32, 11]["region"], "transition")
        self.assertEqual(upstream[64, 11]["refined_area_m2"], 3/4096)
        self.assertEqual(upstream[64, 10]["region"], "interior")
        self.assertEqual(upstream[64, 10]["axis_u"], "y")
        self.assertAlmostEqual(upstream[64, 10]["mean_pressure_x_n"], 8/1024)

    def test_all_differences_share_one_intersection_including_the_finest_grid(self):
        fine = fixture(self.folder/"64", 64, scale=2.)
        finest = fixture(self.folder/"128", 128, scale=5.)
        result = compare([self.coarse, fine, finest])
        interior = result["faces"]["Total"]["interior"]
        self.assertEqual(interior["tiles"], 1)
        for change, scale in zip(interior["changes"], [1., 3., 4.], strict=True):
            self.assertEqual(change["delta_pressure_x_n"], 0.)
            self.assertAlmostEqual(change["delta_shear_x_n"], 8*scale/1024)

    def test_unmatched_clocks_and_repeated_grids(self):
        fine = fixture(self.folder/"64", 64, middle=.009)
        with self.assertRaisesRegex(ValueError, "intervals_s"):
            compare([self.coarse, fine])
        with self.assertRaisesRegex(ValueError, "increasing"):
            compare([self.coarse, self.coarse])

    def test_graded_rows_use_the_coarsest_incident_link_and_match_both_spacings(self):
        low = fixture(self.folder/"96", 96, tip=True, outer=8, minimum=3)
        high = fixture(self.folder/"128", 128, tip=True, outer=6, minimum=3)
        result = compare([low, high])
        self.assertEqual(result["outer_strips"], [8, 6])
        self.assertEqual(result["first_layers"], 3)
        self.assertEqual(result["reduced_columns"], [5, 5])
        self.assertEqual(result["nominal_outer_layers_per_m"], 768)
        label = high/"balance.csv"
        original = label.read_text()
        for key, replacement, error in (("#first=3", "#first=2", "first_layers"),
                                        ("#first=3", "", "first-layer minimum"),
                                        ("#outer=6", "#outer=8", "nominal_outer_layers")):
            label.write_text(original.replace(key, replacement))
            with self.subTest(label=replacement), self.assertRaisesRegex(ValueError, error):
                compare([low, high])
        label.write_text(original)
        path = low/"units.csv"
        with path.open(newline="") as stream:
            data = list(csv.reader(stream))
        full = [r for r in data if r[UNITS.index("wall_stencil")] == "strip"]
        self.assertEqual(len(full), 2)
        # Both cells are in complete tiles. Only the nearest to the
        # clipped tile has a lower-resolution contact along Y.
        distance = UNITS.index("normal_distance_m")
        full[1][distance] = full[0][distance]
        with path.open("w", newline="") as stream:
            csv.writer(stream).writerows(data)
        with self.assertRaisesRegex(ValueError, "First sample"):
            integrate(*inputs(low)[2])

    def test_minimum_applies_to_the_refined_part_of_a_cut_parent_on_either_grade(self):
        h = 1/32
        row = dict(cell=12, patch=7, nx=1., ny=0., nz=0.,
                   strip_fraction_x=0., strip_fraction_y=1., strip_fraction_z=1.)
        # One eighth wet. The unrestricted counts are 1 and 4.
        row["x_m"] = 12.875*h
        for split, minimum, layers in ((8, 3, 3), (32, 3, 4), (32, 6, 6)):
            row["normal_distance_m"] = h/8/(2*layers)
            check_distance(row, 32, split, h, minimum)
            row["normal_distance_m"] = h/8/(2*(layers+1))
            with self.assertRaisesRegex(ValueError, "First sample"):
                check_distance(row, 32, split, h, minimum)
        # Refinement covers only 1/16 of the nominal parent. Its
        # remaining wet volume does not enter the first layer count.
        depth = h/16
        eps = math.ulp(1.)
        for offset, layers in ((.5, 3), (136*eps, 3), (128*eps, 2), (0., 2)):
            row.update(x_m=(12+offset)*h, normal_distance_m=depth/(2*layers))
            check_distance(row, 32, 32, depth, 3)

    def test_shifted_or_non_nested_grids_cannot_be_binned_by_cell_index(self):
        balance = self.coarse/"balance.csv"
        with balance.open(newline="") as stream:
            original = list(csv.reader(stream))
        for key, value in [("offset_x_cells", .25), ("edge", 48)]:
            rows = [r.copy() for r in original]
            for row in rows[1:]:
                row[rows[0].index(key)] = value
            with balance.open("w", newline="") as stream:
                csv.writer(stream).writerows(rows)
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "centred grids"):
                inputs(self.coarse)

    def test_bad_geometry_coverage_interval_and_signed_totals(self):
        for file, column, value, step, message in [
            ("units", "strip_fraction_x", .5, 1, "coverage"),
            ("units", "time_s", .011, 1, "Endpoint"),
            ("patches", "x_m", .3, 2, "geometry changed"),
            ("patches", "time_s", .008, 2, "clock"),
            ("patches", "pressure_pa", -99., 3, "pressure force"),
            ("patches", "ax_m2", -.00012, 1, "area"),
            ("patches", "wall_strips", 2, 1, "inconsistent patch"),
        ]:
            path = self.coarse/(file+".csv")
            original = path.read_bytes()
            with path.open(newline="") as stream:
                rows = list(csv.reader(stream))
            index = 1 + (step-1)*((len(rows)-1)//3)
            rows[index][rows[0].index(column)] = value
            with path.open("w", newline="") as stream:
                csv.writer(stream).writerows(rows)
            with self.subTest(file=file, column=column), self.assertRaisesRegex(ValueError, message):
                integrate(*inputs(self.coarse)[2])
            path.write_bytes(original)
