"""Guard the shared build plan and both README tables."""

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

    def test_both_readmes_match_current_firmware_and_partitions(self):
        rows = matrix.builds()
        for doc in ("README.md", "README.en.md"):
            with self.subTest(doc=doc):
                text = (catalog.ROOT / doc).read_text(encoding="utf-8")
                expected = {}
                for row in rows:
                    name = row["name"] if doc == "README.md" else row["name"].replace("小米", "Xiaomi")
                    values = expected.setdefault(name, ["—", "—", f"`{row['partition']}`"])
                    values[0 if row["track"] == "stable" else 1] = row["version"]
                table = [line for line in text.splitlines()
                         if line.startswith("| ") and line.endswith(("`recovery` |", "`vendor_boot` |"))]
                self.assertCountEqual(table, ["| " + " | ".join([name, *items]) + " |"
                                              for name, items in expected.items()])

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

    def test_releases_match_main_and_upstream_devices_remain_manual(self):
        version = catalog.load(catalog.ROOT / "Cargo.toml")["workspace"]["package"]["version"]
        rows = matrix.builds(tag="v" + version)
        self.assertEqual(rows, matrix.builds())
        self.assertEqual(len(rows), 10)
        self.assertEqual(len({matrix.stem(j, "v" + version) for j in rows}), 10)
        self.assertEqual(len({matrix.stem(j, "a" * 40) for j in rows}), 10)
        with self.assertRaises(ValueError):
            matrix.builds("小米 14", tag="v" + version)
        with self.assertRaises(ValueError):
            matrix.builds(track="Beta", tag="v" + version)
        self.assertEqual(matrix.builds("小米 13")[0]["firmware"], "")
        with self.assertRaises(ValueError):
            matrix.builds(tag="v-invalid")
