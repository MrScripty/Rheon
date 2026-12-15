"""Checks for changing only the first wet portion of a staggered column."""

from dataclasses import replace
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from plate_transition import AREA, END, TOTAL, reference
from plate_transition_reference import shear_pa
from plate_wet import ERRORS, GRIDS, PLACEMENTS, WetCase, analyse, density_comparison, parse


BASE = WetCase(128, 32, .16, 24, 0, 4, 8, 1)


def records(c, stable=True):
    case = ','.join(map(str, vars(c).values()))
    if not stable:
        yield f"LIMIT {case},1.5"
        return
    stress, speed = reference(c.normal, c.wet, c.steps)
    for j, (shear, u) in enumerate(zip(stress, speed, strict=True), 1):
        endpoint = .8*shear_pa(END*j/c.steps)
        for i in range(c.bins):
            yield f"WET {case},{j},{i},{AREA/c.bins},1,{shear},{endpoint},{1.1*u},0,0,0,0"
    yield (f"WORK {case},4740,0,{c.band_columns()},{43228+c.extra_slots()},"
           f"{TOTAL},1e-17,1e-18,.001,.0001,.0001,.01,-.01,.7,.005")


class WetTests(unittest.TestCase):
    def run_study(self, c=BASE, stable=True, edit=None, **options):
        with TemporaryDirectory() as tmp:
            log = Path(tmp)/"wet.log"
            lines = []
            for m in range(1, min(c.reduced, 4)+1):
                lines.extend(records(replace(c, minimum=m), stable))
            if edit:
                edit(lines)
            lines[0] = "test wet_sweep ... "+lines[0]
            log.write_text("\n".join(lines))
            return analyse([log], **options)

    def test_unchanged_outer_spacing_and_both_sides_of_plate(self):
        rows = self.run_study()
        self.assertEqual([r["extra_slots"] for r in rows], [0, 64, 128, 192+416])
        along = self.run_study(replace(BASE, axis=2), profiles=True)
        self.assertEqual(len(along), 32)
        self.assertEqual(along[8]["extra_slots"], 60)
        self.assertEqual(along[8]["first_band"], 2)
        self.assertEqual(along[8]["first_full"], 3)
        self.assertEqual(replace(BASE, wet=.88, minimum=4).extra_slots(), 960)
        self.assertEqual(replace(BASE, wet=1., minimum=4).extra_slots(), 0)
        self.assertEqual(replace(BASE, wet=.04, minimum=3).extra_slots(), 960)

    def test_reference_separates_interval_and_endpoint_shear(self):
        for r in self.run_study():
            self.assertAlmostEqual(r["impulse_error"], 0.)
            self.assertAlmostEqual(r["rms_endpoint_error"], .2)
            self.assertAlmostEqual(r["rms_shear_error"], 0.)
            self.assertAlmostEqual(r["rms_speed_error"], .1)
            self.assertGreater(r["rms_speed_error_m_s"], 0.)
            self.assertGreater(r["final_speed_error_m_s"], 0.)

    def test_rejected_trials_cannot_be_counted_as_results(self):
        self.assertEqual(self.run_study(stable=False), [])
        limits = self.run_study(stable=False, limits=True)
        self.assertEqual(len(limits), 4)
        self.assertAlmostEqual(limits[1]["max_dt_s"], END/36)
        invalid = next(records(BASE, False)).replace(",1.5", ",1")
        for data in [[invalid], list(records(BASE))[:-1], list(records(BASE))*2,
                     [next(records(BASE)), next(records(BASE, False))], ["test result: FAILED"]]:
            with self.assertRaises(ValueError):
                list(parse(data))

    def test_density_matches_placement_clock_and_absolute_errors(self):
        rows = []
        for n in GRIDS:
            for w in PLACEMENTS:
                for m in range(1, 5):
                    case = replace(BASE, normal=n, wet=w, minimum=m)
                    error = -.75 if w == .04 else (n/1024 if w == .02 else 1/n)
                    rows.append(dict(**vars(case), **dict.fromkeys(ERRORS, error)))
        # A different clock with a smaller error cannot enter this comparison.
        other = {**rows[0], "steps": 48, "impulse_error": 0.}
        result = density_comparison([*rows, other])
        self.assertEqual(len(result), 16*len(ERRORS))
        self.assertIsNone(result[0]["improved"])
        self.assertEqual(result[-1]["improved"], 6)
        self.assertEqual(result[-1]["unchanged"], 1)
        self.assertEqual(result[-1]["worst"], .75)
        self.assertEqual(result[-1]["worst_wet"], .04)
        for invalid in [rows+[rows[-1]], [other, *rows[1:]]]:
            with self.assertRaises(ValueError):
                density_comparison(invalid)

    def test_missing_pairs_wrong_storage_and_false_invariance_are_detected(self):
        with self.assertRaisesRegex(ValueError, "Missing"):
            self.run_study(edit=lambda rows: rows.pop(), stable=False)
        def corrupt_storage(rows):
            rows[-1] = rows[-1].replace(",43836,", ",43835,")
        with self.assertRaisesRegex(ValueError, "storage"):
            self.run_study(edit=corrupt_storage)
        def corrupt_energy(rows):
            rows[-1] = rows[-1].replace(",.005", ",.006")
        with self.assertRaisesRegex(ValueError, "Inactive"):
            self.run_study(replace(BASE, wet=1.), edit=corrupt_energy)


if __name__ == "__main__":
    unittest.main()
