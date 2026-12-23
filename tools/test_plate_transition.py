"""Known spatial ownership, signed force and time integration on a band."""

from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from plate_transition import (AREA, END, TOTAL, Case, analyse, parse, profile, reference)
from plate_transition_reference import shear_pa


def records(case, multiplier=1.):
    prefix = ','.join(str(v) for v in vars(case).values())
    stress, speed = reference(case.normal, case.wet, case.steps)
    for j, (shear, u) in enumerate(zip(stress, speed, strict=True), 1):
        for i in range(case.bins):
            share = 1. if case.reduced else 1.-case.changed(i)
            yield (f"BAND {prefix},{j},{i},{AREA/case.bins},{share},{multiplier*shear},"
                   f"{shear_pa(END*j/case.steps)},{u},0,0,0,0")
    changed = 0 if not case.width else 16*min(15, case.width)
    coarse = changed if case.reduced else 0
    omitted = changed - coarse
    yield (f"BUDGET {prefix},{1400-omitted},{omitted},{coarse},36000,"
           f"{multiplier*TOTAL},1e-17,1e-18,0.001,0.0001,0.0001,0.01,-0.01")


class TransitionTests(unittest.TestCase):
    def test_shear_speed_and_impulse_errors_do_not_mix_endpoints_and_means(self):
        c = Case(64, 32, .5, 24, 0, 4, 0)
        lines = list(records(c, .75))
        lines[0] = "test transition_sweep ... "+lines[0]
        [(case, _, samples)] = parse(lines)
        self.assertEqual(case, c)
        self.assertEqual([r.refined for r in samples[:8]], [1., .5, 0., 0., 0., .5, 1., 1.])
        p = profile(c, samples, 1)
        for field in ["ramp_error", "hold_error", "impulse_error"]:
            self.assertAlmostEqual(p[field], -.25)
        self.assertAlmostEqual(p["rms_shear_error"], .25)
        self.assertAlmostEqual(p["rms_speed_error"], 0.)
        self.assertAlmostEqual(p["endpoint_error"], 0.)
        span = Case(64, 32, .5, 24, 2, 4, 0)
        self.assertEqual([span.changed(i) for i in range(8)], [0., 0., 1., 1., 1., 1., 0., 0.])

    def test_malformed_clocks_samples_ownership_and_closure_fail(self):
        lines = list(records(Case(64, 32, 1., 24, 0, 4, 8)))
        for row, field, value in [(0, 7, "2"), (10, 8, "4"), (5, 9, "0.1"), (7, 10, "0"),
                                  (3, 11, "0"), (3, 12, "inf"), (3, 14, "-1"), (-1, 8, "2"), (-1, 9, "1"),
                                  (-1, 12, "1e-5"), (-1, 13, "1e-5"), (-1, 14, "-1")]:
            copied = lines.copy()
            fields = copied[row].split(",")
            fields[field] = value
            copied[row] = ",".join(fields)
            with self.subTest(row=row, field=field), self.assertRaises(ValueError):
                list(parse(copied))
        for bad in [lines[:-1], lines[1:], lines+lines]:
            with self.assertRaises(ValueError):
                list(parse(bad))

    def test_summary_requires_both_controls_and_every_width(self):
        base = Case(64, 32, 1., 24, 0, 0, 0)
        with TemporaryDirectory() as tmp:
            path = Path(tmp)/"solver.log"
            lines = []
            for width, split in base.variants():
                lines.extend(records(Case(64, 32, 1., 24, 0, width, split)))
            path.write_text("\n".join(lines))
            summary = analyse([path])
            self.assertEqual(len(summary), len(base.variants()))
            self.assertEqual(len(analyse([path], profiles=True)), 8*len(summary))
            self.assertAlmostEqual(summary[0]["impulse_error"], 0.)
            path.write_text("\n".join(lines[193:]))
            with self.assertRaisesRegex(ValueError, "Missing matched case"):
                analyse([path])


if __name__ == "__main__":
    unittest.main()
