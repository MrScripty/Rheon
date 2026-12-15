"""Separate resolution below the step from the measured wet inlet."""

from contextlib import redirect_stderr, redirect_stdout
import io
import math
import unittest
from unittest.mock import patch

import backstep_inlet as step
from test_backstep_gaps import EARLY, LATE, REFERENCE


def grid(n, grading, **options):
    return step.graded_inlet(
        REFERENCE, n, 0.1, grading, ledge=EARLY, roof=LATE, **options
    )


def cli(n, *options):
    with patch.object(step.backstep_reference, "load", return_value=REFERENCE):
        step.main(
            ["ref", str(n), ".1", "--ledge", ".1", ".8", "--roof", ".2", ".9", *options]
        )


def output(n, *options):
    stream = io.StringIO()
    with redirect_stdout(stream):
        cli(n, *options)
    return stream.getvalue()


class SpacingTests(unittest.TestCase):
    def test_study_controls_only_renumber_wet_panels_and_preserve_moments(self):
        for n, below, cap, expected in (
            (8, 8, 0.0625, 20),
            (8, 8, 0.125, 12),
            (8, 4, None, 4),
            (4, 8, None, 8),
        ):
            with self.subTest(n=n, below=below, cap=cap):
                base = ["--grading", "5"]
                new = [*base, "--below-layers", str(below)]
                if cap is not None:
                    new.extend(["--max-below-dy", str(cap)])
                original = output(n, *base).splitlines()
                modified = output(n, *new).splitlines()
                self.assertEqual(original[0], modified[0])
                self.assertEqual(len(modified), expected + 8 * n + 1)
                self.assertEqual(
                    [s.partition(",")[2] for s in modified[expected + 1 :]],
                    [s.partition(",")[2] for s in original[n + 1 :]],
                )
                self.assertEqual(
                    output(n, *base, "--moments"), output(n, *new, "--moments")
                )

    def test_subdivision_keeps_exact_endpoints_and_dry_values(self):
        # Three uniform thirds need two equal pieces each. A graded layer
        # narrower than the cap must retain its exact original coordinates.
        for grading, below, cap in ((0, 3, 0.2), (5, 8, 0.0625), (8, 5, 0.12)):
            original = grid(below, grading)[:below]
            rows = grid(7, grading, below_layers=below, max_below_dy=cap)
            self.assertEqual([r[0] for r in rows], list(range(len(rows))))
            self.assertTrue(all(a[2] == b[1] for a, b in zip(rows, rows[1:])))
            index = 0
            for _, lo, hi, *_ in original:
                count = math.ceil((hi - lo) / cap)
                self.assertEqual(rows[index][1], lo)
                self.assertEqual(rows[index + count - 1][2], hi)
                for _, a, b, *state in rows[index : index + count]:
                    self.assertEqual(state, [0, 0, 1e-6, 10])
                    self.assertAlmostEqual(b - a, (hi - lo) / count, delta=2e-16)
                index += count
            self.assertEqual(rows[index][1], 1)
            self.assertEqual(
                [r[1:] for r in rows[index:]], [r[1:] for r in grid(7, grading)[7:]]
            )

    def test_defaults_and_uniform_grid_limit(self):
        self.assertEqual(output(7, "--m"), output(7, "--moments"))
        for grading in ("0", "2.7", "8"):
            args = ["--grading", grading]
            self.assertEqual(
                output(7, *args),
                output(7, *args, "--below-layers", "7", "--max-below-dy", "1"),
            )
        self.assertEqual(
            grid(8, 5, max_below_dy=0.125),
            grid(8, 5, below_layers=8, max_below_dy=0.125),
        )
        full = grid(28, 0, below_layers=32)
        self.assertEqual(len(full), 256)
        self.assertEqual(full, grid(28, 0, below_layers=1, max_below_dy=1 / 32))
        for params in (
            dict(below_layers=33),
            dict(below_layers=1, max_below_dy=math.nextafter(1 / 32, 0)),
            dict(below_layers=30, max_below_dy=1 / 32),
        ):
            with self.assertRaises(ValueError):
                grid(28, 0, **params)

    def test_invalid_controls_fail_before_writing(self):
        for flag, values in [
            ("--below-layers", ["0", "-1", "2.5", "nan", "inf", "100000000"]),
            ("--max-below-dy", ["0", "-1", "nan", "inf", "1e-320"]),
        ]:
            for args in ([flag, "1"], *[["--grading", "2", flag, x] for x in values]):
                out, err = io.StringIO(), io.StringIO()
                with (
                    self.subTest(args=args),
                    redirect_stdout(out),
                    redirect_stderr(err),
                ):
                    with self.assertRaises(SystemExit) as failure:
                        cli(4, "--moments", *args)
                    self.assertEqual(failure.exception.code, 2)
                    self.assertEqual(out.getvalue(), "")
                    if len(args) == 2:
                        self.assertIn("require --grading", err.getvalue())
        for params in (dict(below_layers=True), dict(max_below_dy=True)):
            with self.assertRaises(ValueError):
                grid(4, 0, **params)


if __name__ == "__main__":
    unittest.main()
