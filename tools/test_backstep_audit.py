"""A synthetic two-step budget on a 5 × 9 m cross-section, with a 4 × 1 m step."""

from contextlib import redirect_stderr, redirect_stdout
import csv
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import backstep_audit as audit


def fixture(directory):
    # dx=0.5, dy=1. The wet volume is 41 m³ and wetted area 11 m².
    directory.mkdir()
    (directory / "metadata.csv").write_text(
        "x_per_h,n,downstream_h,dt_max,samples,mode,backend,rho,nu,h,u_ref,nz,dz\n"
        f"2,1,1,0.5,1,limited,mg,1,{1 / 36000},1,1,4,0.25\n"
    )
    (directory / "inlet.csv").write_text(
        "n,j,u,v_high,k,omega\n" + "".join(f"1,{j},1,0,1e-6,10\n" for j in range(1, 9))
    )
    # Linear p=2+y gives distinct adjacent and extrapolated pressures.
    with (directory / "fields.csv").open("w") as f:
        print("step,time,i,j,x,y,u,v,k,omega,p", file=f)
        for i in range(10):
            for j in range(int(i < 8), 9):
                print(
                    f"2,1,{i},{j},{i / 2 - 3.75},{j + 0.5},{int(j > 0)},0,1e-6,10,{2.5 + j}",
                    file=f,
                )
    with (directory / "walls.csv").open("w") as f:
        print(
            "step,time,wall,i,j,x,y,p,p_cell,shear_x,shear_y,k_flux,omega_flux", file=f
        )
        for i in range(10):
            x = i / 2 - 3.75
            print(f"2,1,roof,{i},9,{x},9,11,10.5,1,0,-1e-6,1", file=f)
            if i < 8:
                print(f"2,1,plateau,{i},1,{x},1,3,3.5,1,0,-1e-6,1", file=f)
            else:
                print(f"2,1,floor,{i},0,{x},0,2,2.5,-1,0,-1e-6,1", file=f)
        print("2,1,riser,8,0,0,0.5,2.5,2.5,0,-2,-1e-6,1", file=f)

    row = dict.fromkeys(audit.HEADERS["steps"], 0)
    row.update(
        dt=0.5,
        imposed=8,
        inlet=8,
        outlet=8,
        inlet_outward=-8,
        backflow=2,
        div_max=1e-12,
        courant=0.25,
        closure_z=-2e-15,
        pressure_x=-2.5,
        pressure_y=-12,
        shear_x=4,
        shear_y=-2,
        panel_pressure_x=-2.5,
        panel_pressure_y=-12,
        panel_shear_x=4,
        panel_shear_y=-2,
        floor_pressure_y=-2.5,
        roof_pressure_y=52.5,
        floor_shear_x=-1,
        roof_shear_x=5,
        uncapped=0.125,
        molecular=0.125,
        work=0.25,
    )
    # Hold both means constant. Inlet and backflow have the same scalars.
    for q, value, flux in (("k", 1e-6, -1e-6), ("omega", 10, 1)):
        row[q + "_before"] = row[q + "_after"] = value
        row[q + "_in"] = row[q + "_out"] = row[q + "_imposed"] = 10 * value * 0.5 / 41
        wall = row[q + "_wall"] = row[q + "_panel"] = flux * 11 * 0.5 / 41
        row[q + ("_sink" if wall > 0 else "_gain")] = abs(wall)
    with (directory / "steps.csv").open("w", newline="") as f:
        out = csv.DictWriter(f, row.keys())
        out.writeheader()
        for step in (1, 2):
            out.writerow(dict(row, step=step, time=step / 2, attempts=step))


class AuditTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.case = Path(temp.name) / "one"
        fixture(self.case)

    def test_signed_forces_wet_volume_and_backflow(self):
        r = audit.audit(self.case)
        self.assertEqual(
            (r["steps"], r["retries"], r["field_rows"], r["wall_rows"]), (2, 1, 82, 21)
        )
        self.assertEqual(r["backflow_m3"], 2)
        self.assertEqual(r["max_closure_ns"], 2e-15)
        self.assertEqual(r["max_force_error_n"], 0)
        self.assertLess(r["max_omega_wall_error"], 1e-15)

    def change(self, name, column, value, error):
        path = self.case / f"{name}.csv"
        original = path.read_text()
        rows = list(csv.reader(original.splitlines()))
        rows[1][rows[0].index(column)] = value
        with path.open("w", newline="") as out:
            csv.writer(out).writerows(rows)
        with self.assertRaisesRegex(ValueError, error):
            audit.audit(self.case)
        path.write_text(original)

    def test_rejects_bad_intermediate_step_even_if_final_snapshot_is_complete(self):
        for key, value, reason in [
            ("time", 0.49, "chronology"),
            ("step", 2, "chronology"),
            ("attempts", 0, "chronology"),
            ("div_max", 2e-7, "divergence"),
            ("courant", 1, "Courant"),
            ("inlet_outward", 8, "flux_error"),
            ("backflow", -1, "negative backflow"),
            ("backflow", 0, "k_in_error"),
            ("imposed", 9, "flux_error"),
            ("closure_y", 0.001, "closure"),
            ("panel_shear_y", 2, "force_error"),
            ("work", 0.5, "strain work"),
            ("omega_wall", 0, "omega_wall_error"),
            ("k_out", 0, "inconsistent k defect"),
            ("omega_before", 20, "omega_mean_error"),
        ]:
            with self.subTest(key=key):
                self.change("steps", key, value, reason)

    def test_rejects_inconsistent_profiles_and_traces(self):
        for change in [
            ("inlet", "j", 0, "inlet at layer"),
            ("inlet", "u", 2, "flux_error"),
            ("fields", "step", 1, "clock"),
            ("fields", "u", "nan", "nonfinite"),
            ("fields", "u", 0.3, "profile_flux_error"),
            ("fields", "k", 0.1, "k_mean_error"),
            ("walls", "p", 10.5, "pressure_error"),
            ("walls", "shear_x", -1, "force_error"),
            ("walls", "omega_flux", -1, "omega_wall_error"),
        ]:
            with self.subTest(change=change):
                self.change(*change)

    def test_rejects_truncated_outputs(self):
        for name in ("inlet", "steps", "walls", "fields"):
            with self.subTest(name=name):
                path = self.case / f"{name}.csv"
                original = path.read_text()
                path.write_text("".join(original.splitlines(keepends=True)[:-1]))
                with self.assertRaisesRegex(ValueError, f"truncated {name}"):
                    audit.audit(self.case)
                path.write_text(original)

    def test_cli_never_emits_a_success_table_for_a_partial_batch(self):
        other = self.case.with_name("two")
        fixture(other)
        args = [str(self.case), str(other)]
        with redirect_stdout(StringIO()) as out:
            audit.main(args)
        self.assertEqual(
            [r["case"] for r in csv.DictReader(out.getvalue().splitlines())],
            ["one", "two"],
        )
        fields = other / "fields.csv"
        fields.write_text(fields.read_text()[:-2])
        with redirect_stdout(StringIO()) as out, redirect_stderr(StringIO()) as err:
            with self.assertRaises(SystemExit) as status:
                audit.main(args)
        self.assertEqual(status.exception.code, 2)
        self.assertIn("truncated fields.csv", err.getvalue())
        self.assertEqual(out.getvalue(), "")


if __name__ == "__main__":
    unittest.main()
