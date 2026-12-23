"""Independent MAC face quadrature and controlled energy histories."""

import csv
from functools import lru_cache
import io
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import vortex_decay as vortex


@lru_cache
def quadrature(n, nested, time):
    """Integrate the velocity on each cell face by its antiderivative."""
    a = .5*math.exp(-math.pi**2*time/32)
    slabs = [(n, 0, n)]
    if nested:
        slabs = [(n//2, 0, n//8), (n, n//4, 3*n//4), (n//2, 3*n//8, n//2)]
    energy, px, py = [], [], []
    for edge, first, stop in slabs:
        # The field is independent of z, so sum the depth in one pass.
        mass = .25/edge**2
        angle = 2*math.pi/edge
        x = [math.sin(angle*i - math.pi*time/2 + .37) for i in range(edge+1)]
        y = [math.sin(angle*j + .23) for j in range(edge+1)]
        for i in range(first, stop):
            for j in range(edge):
                u0 = .25+a*x[i]*(y[j+1]-y[j])/angle
                u1 = .25+a*x[i+1]*(y[j+1]-y[j])/angle
                v0 = -a*y[j]*(x[i+1]-x[i])/angle
                v1 = -a*y[j+1]*(x[i+1]-x[i])/angle
                energy.append(.25*mass*(u0*u0 + u1*u1 + v0*v0 + v1*v1))
                px.append(.5*mass*(u0+u1))
                py.append(.5*mass*(v0+v1))
    return tuple(map(math.fsum, (energy, px, py)))


def history(mode="moment", n=16, steps=4, backend="cpu-mg"):
    """Signed stage increments and an independent paired metric for moment."""
    nested = mode != "uniform"
    moment = mode in ("moment", "zero-mean", "damped", "affine", "cubic", "combined", "skew", "cycle", "span", "matched")
    before = quadrature(n, nested, 0.)[0]
    paired = before + (2e-5 if moment else 0.)
    dt = .0625/steps
    rows = []
    for step in range(1, steps+1):
        sign = (-1)**step
        transported = before+1e-6
        prescribed = 1e-6 if nested else 0.
        diffused = transported-.004*dt+prescribed+1.25e-6
        work = sign*2e-6 if nested else 0.
        after = diffused + work - 3e-6
        residual = -work
        if moment:
            p_transport = paired+3e-6
            p_diffusion = p_transport - .004*dt + 1.25e-6
            p_after = p_diffusion - work - 4e-6
        else:
            p_transport, p_diffusion, p_after = transported, diffused, after
        rows.append(dict(
            backend=backend, n=n, steps=steps, mode=mode, passes=8 if nested else 0,
            step=step, time_s=dt*step, dt_s=dt, before_j=before, transported_j=transported,
            diffused_j=diffused, after_j=after, paired_before_j=paired,
            paired_transported_j=p_transport, paired_diffused_j=p_diffusion, paired_after_j=p_after,
            dissipation_w=.004, prescribed_work_j=prescribed, explicit_correction_j=1.25e-6,
            projection_work_j=work, projection_loss_j=3e-6,
            paired_projection_work_j=-work if moment else work,
            paired_projection_loss_j=4e-6 if moment else 3e-6,
            interface_residual_j=residual, paired_residual_j=-residual if moment else residual,
            momentum_x_ns=.0625+3e-6, momentum_y_ns=4e-6 if step == 2 else 0., momentum_z_ns=0.,
            transfer_x_ns=0., transfer_y_ns=1e-6 if moment else 0., transfer_z_ns=0.,
            rms_m_s=.025, max_m_s=.1 if step == 2 else .05,
            interface_rms_m_s=.001 if nested else 0., interface_max_m_s=.004 if nested else 0.,
            divergence_s_inv=2e-10/step, flux_error_m3_s=3e-13/step if nested else 0.,
        ))
        before, paired = after, p_after
    return rows


class VortexDecayTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def write(self, rows, name="vortex.csv"):
        path = self.folder/name
        with path.open("w", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=rows[0].keys())
            writer.writeheader()
            writer.writerows(rows)
        return path

    def test_quadrature_of_translating_field_and_continuum_dissipation(self):
        for t in (0., .01, .0625):
            for n in (16, 24, 64):
                for nested in (False, True):
                    kinetic, px, py = quadrature(n, nested, t)
                    self.assertAlmostEqual(px, .0625, places=15)
                    self.assertAlmostEqual(py, 0., places=15)
                    self.assertAlmostEqual(vortex.energy_j(t, n, nested), kinetic, places=15)
        self.assertEqual(vortex.energy_j(0.), 3/128)
        dt = 1e-5
        rate = (vortex.energy_j(.05+dt)-vortex.energy_j(.05-dt))/(2*dt)
        amplitude = .5*math.exp(-8*math.pi**2*.05/256)
        self.assertAlmostEqual(rate, -4*math.pi**2/256*.25*amplitude**2, places=12)

    def test_each_method_and_signed_energy_summaries(self):
        modes = ["uniform", "slope", "split", "moment", "zero-mean",
                 "damped", "affine", "cubic", "combined", "skew", "cycle", "span", "matched"]
        paths = [self.write(history(method, n=24, backend="cuda-mg"), method+".csv")
                 for method in modes]
        output = io.StringIO()
        with patch("sys.argv", ["vortex_decay", *map(str, paths)]), patch("sys.stdout", output):
            vortex.main()
        tables = list(csv.DictReader(io.StringIO(output.getvalue())))
        self.assertEqual([r["mode"] for r in tables], modes)
        for i, row in enumerate(tables):
            first = quadrature(24, i != 0, 0.)[0]
            expected = quadrature(24, i != 0, .0625)[0]
            prescribed = 4e-6 if i else 0.
            loss = -4e-6 + .00025 - prescribed - 5e-6 + 12e-6
            final = first-loss
            for key, value in dict(
                initial_sampled_j=first, final_sampled_j=expected, sampled_loss_j=first-expected,
                final_j=final, sampled_error_j=final-expected, loss_j=loss,
                continuum_error_j=final-vortex.energy_j(.0625),
                continuum_loss_j=3/128-vortex.energy_j(.0625), transport_loss_j=-4e-6,
                viscous_loss_j=.00025-prescribed-5e-6, dissipation_j=.00025,
                prescribed_work_j=prescribed, explicit_correction_j=5e-6,
                projection_loss_j=12e-6, projection_work_j=0., projection_net_loss_j=12e-6,
                paired_viscous_gap_j=4e-6 if i >= 3 else 0.,
                paired_loss_j=-12e-6+.00025-5e-6+16e-6 if i >= 3 else loss,
                paired_projection_net_loss_j=16e-6 if i >= 3 else 12e-6,
                interface_residual_j=0., peak_abs_interface_residual_j=2e-6 if i else 0.,
                peak_drift_ns=5e-6, transfer_y_ns=4e-6 if i >= 3 else 0.,
                rms_m_s=.025, max_m_s=.05, peak_divergence_s_inv=2e-10,
                peak_flux_error_m3_s=3e-13 if i else 0.,
            ).items():
                with self.subTest(mode=row["mode"], key=key):
                    self.assertAlmostEqual(float(row[key]), value, places=14)

    def test_nonbinary_steps_and_signed_stage_changes_are_retained(self):
        rows = history("moment", steps=7)
        time = 0.
        for r in rows:
            time += r["dt_s"]
            r["time_s"] = time
        path = self.write(rows)
        self.assertEqual(vortex.load(path), rows)
        result = vortex.audit([path])[0]
        self.assertAlmostEqual(result["projection_work_j"], -2e-6)
        self.assertAlmostEqual(result["paired_projection_work_j"], 2e-6)
        self.assertAlmostEqual(result["paired_residual_j"], -2e-6)

    def test_clock_schema_and_incomplete_last_file_prevent_publication(self):
        full = self.write(history())
        truncated = self.write(history("uniform")[:-1], "short.csv")
        output, error = io.StringIO(), io.StringIO()
        with patch("sys.argv", ["vortex_decay", str(full), str(truncated)]), \
                patch("sys.stdout", output), patch("sys.stderr", error), self.assertRaises(SystemExit) as status:
            vortex.main()
        self.assertEqual(status.exception.code, 2)
        self.assertIn("Incomplete vortex history", error.getvalue())
        self.assertEqual(output.getvalue(), "")
        full.write_text("backend,n,steps\n")
        with self.assertRaisesRegex(ValueError, "vortex decay CSV header"):
            vortex.load(full)
        with self.assertRaisesRegex(ValueError, "excessive vortex steps"):
            vortex.load(self.write(history()*2))

    def test_control_and_energy_identity_failures(self):
        for mode, index, change, reason in [
            ("uniform", 0, dict(passes=1), "pass count"),
            ("split", 0, dict(passes=0), "pass count"),
            ("cycle", 0, dict(passes=0), "pass count"),
            ("cycle", 1, dict(mode="skew"), "Changed method"),
            ("matched", 1, dict(mode="span"), "Changed method"),
            ("moment", 0, dict(n=20), "grid or step count"),
            ("moment", 0, dict(steps=4097), "grid or step count"),
            ("moment", 0, dict(steps=2.5), "integer for steps"),
            ("moment", 0, dict(backend="cuda"), "Unexpected backend"),
            ("moment", 1, dict(backend="cuda-mg"), "Changed method"),
            ("moment", 0, dict(mode="other"), "Unexpected vortex mode"),
            ("moment", 2, dict(step=4), "Nonconsecutive"),
            ("moment", 1, dict(time_s=.02), "Incorrect vortex clock"),
            ("moment", 0, dict(dt_s=.125), "Incorrect vortex clock"),
            ("moment", 1, dict(flux_error_m3_s=math.inf), "Nonfinite flux_error"),
            ("moment", 1, dict(paired_diffused_j=math.nan), "Nonfinite paired_diffused"),
            ("uniform", 0, dict(interface_rms_m_s=.1), "artificial interface terms"),
            ("slope", 2, dict(transfer_z_ns=1e-12), "Unexpected moment transfer"),
            ("split", 2, dict(paired_residual_j=-1e-12), "paired metric difference"),
            ("slope", 2, dict(paired_after_j=.1), "paired metric difference"),
            ("moment", 0, dict(before_j=3/128), "initial sampled energy"),
            ("moment", 1, dict(before_j=.02), "Inconsistent energy history"),
            ("moment", 1, dict(paired_before_j=.02), "paired_energy history"),
            ("moment", 2, dict(interface_residual_j=0.), "interface work"),
            ("zero-mean", 2, dict(paired_residual_j=0.), "paired_interface work"),
            ("span", 2, dict(paired_residual_j=0.), "paired_interface work"),
            ("matched", 2, dict(paired_residual_j=0.), "paired_interface work"),
            ("moment", 2, dict(projection_work_j=.01), "Inconsistent projection work"),
            ("moment", 3, dict(paired_projection_loss_j=.001), "paired_projection work"),
            ("moment", 3, dict(projection_loss_j=-.001), "Negative energy"),
            ("moment", 0, dict(prescribed_work_j=-1e-6), "viscous work"),
            ("moment", 3, dict(explicit_correction_j=-1e-6), "Negative dissipation"),
            ("moment", 2, dict(rms_m_s=.3), "Invalid velocity RMS"),
            ("moment", 2, dict(interface_max_m_s=.0001), "Invalid interface RMS"),
            ("moment", 2, dict(divergence_s_inv=-.1), "Negative divergence"),
            ("moment", 2, dict(momentum_y_ns=.01), "Momentum drift exceeds"),
            ("moment", 3, dict(rms_m_s=1e-5, momentum_x_ns=.0625, interface_rms_m_s=0.),
             "Kinetic energy exceeds"),
        ]:
            rows = history(mode)
            rows[index].update(change)
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, reason):
                vortex.load(self.write(rows))


if __name__ == "__main__":
    unittest.main()
