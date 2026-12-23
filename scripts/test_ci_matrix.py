"""Guard the ten automatic builds and the separate tag-release path."""

import unittest

import ci_matrix as matrix
import firmware_catalog as catalog


class BuildPlan(unittest.TestCase):
    def test_main_uses_only_current_pins_and_has_no_duplicates(self):
        rows = matrix.builds()
        expected = {(device, track): pin for track, path in catalog.MANIFESTS.items()
                    for device, pin in catalog.load(catalog.ROOT / path).items()}
        self.assertEqual(len(rows), len(expected))
        self.assertEqual({(j["device"], j["track"]) for j in rows}, expected.keys())
        self.assertEqual(len({(j["model"], j["track"]) for j in rows}), len(rows))
        for j in rows:
            pin = expected[j["device"], j["track"]]
            self.assertEqual((j["version"], j["firmware"], j["partition"], j["digest"]),
                             (pin["version"], pin["version"], pin["partition"], pin["sha256"]))

    def test_manual_selection_uses_names_and_never_falls_back(self):
        self.assertEqual(len(matrix.builds(track="正式版")), 6)
        self.assertEqual(len(matrix.builds(track="Beta")), 4)
        self.assertEqual([j["track"] for j in matrix.builds("小米 14")], ["stable"])
        self.assertEqual([j["track"] for j in matrix.builds("小米 18 Pro")], ["stable", "beta"])
        self.assertEqual(matrix.builds("REDMI K100 Pro Max", "Beta")[0]["partition"], "recovery")
        self.assertEqual(matrix.builds("小米 18 Pro Max", "Beta")[0]["partition"], "vendor_boot")
        for device, channel in [("小米 17 Ultra", "Beta"), ("小米 14", "Beta"),
                                ("小米 18", "test"), ("../devices", "正式版")]:
            with self.assertRaises(ValueError):
                matrix.builds(device, channel)

    def test_upstream_choices_and_tagged_builds_keep_default_profiles(self):
        version = catalog.load(catalog.ROOT / "Cargo.toml")["workspace"]["package"]["version"]
        rows = matrix.builds(tag="v" + version)
        self.assertEqual({j["device"] for j in rows}, {p.stem for p in (catalog.ROOT / "devices").glob("*.toml")})
        self.assertEqual({j["track"] for j in rows}, {"stable"})
        self.assertEqual(matrix.builds("小米 13")[0]["firmware"], "")
        with self.assertRaises(ValueError):
            matrix.builds(tag="v-invalid")
