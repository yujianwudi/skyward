"""Offline contract tests for the official builder and the six phone profiles."""
import hashlib
from pathlib import Path
import tempfile
import unittest

import device_image as image
import firmware_catalog as catalog


class DeviceImages(unittest.TestCase):
    def test_all_records_resolve_without_changing_device_files(self):
        root = catalog.ROOT
        stable = catalog.load(root / catalog.MANIFEST)
        beta = catalog.load(root / catalog.BETA_MANIFEST)
        self.assertEqual(set(stable), set(catalog.SUFFIXES))
        self.assertEqual(set(beta), {*catalog.VENDOR_BUILDS, "songyuan"})
        cases = [(key, track, pin) for track, rows in (("stable", stable), ("beta", beta))
                 for key, pin in rows.items()]
        cases.extend((p.parent.parent.name, p.parent.name, catalog.load(p))
                     for p in (root / "ci/history").glob("*/*/*.toml"))
        for key, track, pin in cases:
            with self.subTest(device=key, version=pin["version"]):
                path, row = image.profile(key, track, pin["version"])
                self.assertEqual(row, pin)
                original = path.read_bytes()
                with image.build_config(path, pin) as generated:
                    cfg = catalog.load(generated)
                    self.assertEqual(cfg["device"]["codename"], key)
                    if key in catalog.VENDOR_BUILDS:
                        self.assertNotIn("stock", cfg)
                        self.assertEqual(path, generated)
                    else:
                        self.assertNotEqual(path, generated)
                        self.assertEqual(cfg["stock"], image.stock_fields(row))
                        self.assertEqual(cfg["image_base"]["track"], track)
                        self.assertEqual(cfg["image_base"]["sha256"], pin["sha256"])
                self.assertEqual(path.read_bytes(), original)

    def test_existing_upstream_phones_use_the_original_packer(self):
        for p in (catalog.ROOT / "devices").glob("*.toml"):
            if p.stem not in catalog.SUFFIXES:
                with self.subTest(device=p.stem):
                    self.assertEqual(image.profile(p.stem), (p, None))
                    with image.build_config(p, None) as config:
                        self.assertEqual(config, p)

    def test_missing_or_wrong_build_does_not_select_another_channel(self):
        for key, track, version in [("houji", "beta", ""), ("nezha", "beta", ""),
                                    ("madrid", "stable", "OS4.0.100.2.XEOCNXM"),
                                    ("hongkong", "beta", "OS4.0.100.2.XEOCNXM"),
                                    ("venice", "stable", "OS4.0.999.0.XEQCNXM")]:
            with self.subTest(device=key, track=track), self.assertRaises(ValueError):
                image.profile(key, track, version)

    def test_different_stock_or_truncation_is_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "sample.img"
            data = bytes(1 << 20)
            row = dict(mib=1, sha256=hashlib.sha256(data).hexdigest())
            p.write_bytes(data)
            image.check_stock(p, row)
            for other in [b"X" + data[1:], data[:-1]]:
                p.write_bytes(other)
                with self.assertRaises(ValueError):
                    image.check_stock(p, row)

    def test_configured_mount_workaround_is_scoped_to_xiaomi_14(self):
        phones = [p.stem for p in (catalog.ROOT / "devices").glob("*.toml")
                  if catalog.load(p)["device"].get("stage_vndk")]
        self.assertEqual(phones, ["houji"])


if __name__ == "__main__":
    unittest.main()
