"""Reconstruct staggered links on the physical face lattice without solver metadata."""

import unittest

from bracket_footprint import columns, verify


FACE = "+X 0.79"


def sites():
    # The last tangential cell at y=39 belongs to an incomplete
    # tile straddling 0.42 m. A diagonal splits the middle patch.
    for y, share, parts in ((37, .5, 1), (38, 1., 2), (39, .5, 1)):
        for _ in range(parts):
            yield 75+96*(y+96*48), "x", (FACE, y//3, 16), (0., share, 0.), 1/(parts*96**2)


def summary(core="full"):
    method = "edge-strip-forced@0.0078125"
    if core != "full":
        method += "#core="+core
    return dict(core=core, edge=96, intervals_s=[(.001, .001)], target_m_s=.1, ramp_s=.006,
                patches=4, wall_strips=32, strip_depth_m=.0078125, conflicts=2,
                columns=2, excluded=0, wall_method=method, faces={"Total": {}, FACE: {}})


class FootprintTests(unittest.TestCase):
    def test_grading_cannot_discard_or_replace_any_unrestricted_link(self):
        links = columns(sites(), 96)
        graded = summary("tip")
        graded.update(outer_strips=8, reduced_columns=1)
        graded["wall_method"] += "#outer=8"
        self.assertEqual(verify(summary(), graded, links, links)["Total"], 1)
        with self.assertRaisesRegex(ValueError, "Graded columns"):
            verify(summary(), dict(graded, reduced_columns=0), links, links)
        first, last = sorted(links)
        with self.assertRaisesRegex(ValueError, "Missing or changed"):
            verify(summary(), graded, links, {first: links[first], last: links[first]})
        with self.assertRaisesRegex(ValueError, "Missing or changed"):
            verify(summary(), dict(graded, columns=1, excluded=1), links, {first: links[first]})

    def test_only_links_with_two_complete_tiles_survive_on_the_target(self):
        links = columns(sites(), 96)
        self.assertEqual(len(links), 2)
        first, last = sorted(links)
        self.assertEqual(links[last], ((FACE, 12, 16), (FACE, 13, 16)))
        # Tile 13 ends at 0.4375 m. The last complete tile is 12.
        for core in ("tip", "x", "all"):
            selected = dict(summary(core), columns=1, excluded=1)
            self.assertEqual(verify(summary(), selected, links, {first: links[first]}),
                             {"Total": 1, FACE: 1})
            with self.assertRaisesRegex(ValueError, "Missing or changed"):
                verify(summary(), selected, links, {last: links[last]})
            with self.assertRaisesRegex(ValueError, "Unexpected links"):
                verify(summary(), summary(core), links, links)
        for core in ("front", "inner", "z", "y"):
            self.assertEqual(verify(summary(), summary(core), links, links)["Total"], 0)
            with self.assertRaisesRegex(ValueError, "Missing or changed"):
                verify(summary(), dict(summary(core), columns=1, excluded=1), links,
                       {last: links[last]})

    def test_incompatible_clocks_methods_and_counts_are_rejected(self):
        links = columns(sites(), 96)
        for key, value in (("intervals_s", [(.002, .002)]), ("conflicts", 3), ("excluded", 2),
                           ("edge", 128), ("wall_method", "edge-strip@0.0078125#core=front")):
            with self.subTest(key=key), self.assertRaises(ValueError):
                verify(summary(), dict(summary("front"), **{key: value}), links, links)
        with self.assertRaisesRegex(ValueError, "unrestricted"):
            verify(summary("inner"), summary("tip"), links, {})

    def test_orphan_half_patch_and_lattice_wrap_are_invalid(self):
        with self.assertRaisesRegex(ValueError, "Unpaired"):
            columns(list(sites())[:-1], 96)
        wrapped = [(i, "z", ("−Z 0.28", 9, 16), (.5, 0., 0.), 1/96**2) for i in (95, 96)]
        with self.assertRaisesRegex(ValueError, "Unpaired"):
            columns(wrapped, 96)
        with self.assertRaisesRegex(ValueError, "support area"):
            columns(list(sites())[::2], 96)


if __name__ == "__main__":
    unittest.main()
