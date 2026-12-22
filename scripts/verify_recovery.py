#!/usr/bin/env python3
"""Check a standalone Skyward recovery against its stock image and CI inputs."""
import argparse
import hashlib
from pathlib import Path
import struct
import subprocess
import tomllib


def require(condition, message):
    if not condition:
        raise ValueError(message)


def verify_footer(stock, image):
    """Check the output layout and local digest, not a manufacturer signature."""
    require(len(image) == len(stock) >= 4096 and image[:8] == b"ANDROID!", "wrong partition size or header")

    def footer(data):
        magic, major, minor, size, pos, length = struct.unpack_from(">4sIIQQQ", data, len(data) - 64)
        require((magic, major, minor) == (b"AVBf", 1, 0), "invalid image footer")
        require(0 < size <= pos and 256 <= length <= len(data) - 64 - pos, "invalid vbmeta bounds")
        meta = data[pos:pos + length]
        require(meta[:4] == b"AVB0", "missing vbmeta")
        return size, meta

    _, original = footer(stock)
    size, meta = footer(image)
    require(meta[112:120] == original[112:120], "rollback index changed")
    require(len(meta) >= 464 and meta[12:20] == bytes(8) and meta[28:32] == bytes(4),
            "unexpected vbmeta layout")
    # skyward-pack emits one SHA-256 descriptor immediately after the AVB header.
    tag, length, covered, algorithm, name_len, salt_len, digest_len = struct.unpack_from(">QQQ32sIII", meta, 256)
    require((tag, covered, algorithm.rstrip(b"\0")) == (2, size, b"sha256"), "bad hash descriptor")
    require((name_len, salt_len, digest_len) == (8, 32, 32) and length == 192,
            "unexpected partition, salt or digest length")
    require(meta[388:396] == b"recovery", "not a recovery partition")
    h = hashlib.sha256(meta[396:428])
    h.update(memoryview(image)[:size])
    require(h.digest() == meta[428:460], "recovery image digest mismatch")


def verify_properties(device, stock, image):
    # The OTA release and the recovery ramdisk's own incremental build are
    # not interchangeable. The exact stock partition is pinned by SHA-256.
    # Mirror skyward-pack's BUILD_VERSION exclusions, comparing all other
    # properties byte for byte (including incremental, ADB and OTA policy).
    excluded = {b"ro.build.version.release", b"ro.build.version.security_patch",
                b"ro.vendor.build.security_patch"}
    expected = b"".join(line for line in stock.splitlines(keepends=True)
                        if line.partition(b"=")[0] not in excluded)
    require(f"ro.product.system.device={device}".encode() in stock.splitlines(), "stock device mismatch")
    require(image == expected, "recovery properties differ from checked stock")


def verify(device, stock, image, tools, config=None):
    config = config or (Path("devices") / f"{device}.toml")
    cfg = tomllib.loads(config.read_text(encoding="utf-8"))
    require(cfg["device"]["codename"] == device, "config codename mismatch")
    if "image_base" in cfg:
        pin = cfg["image_base"]
        require(pin["partition"] == "recovery" and pin["track"] in ("stable", "beta")
                and pin["version"] == cfg["stock"]["version"] and pin["sha256"] == cfg["stock"]["recovery"],
                "embedded recovery firmware identity mismatch")
    original = stock.read_bytes()
    require(hashlib.sha256(original).hexdigest() == cfg["stock"]["recovery"], "incorrect stock SHA-256")
    verify_footer(original, image.read_bytes())

    def cat(source, name):
        return subprocess.check_output([tools / "skyward-pack", "cat", source, name])

    for entry, path in (("skyward/device.toml", config),
                        ("system/bin/recovery", tools / "skyward"),
                        ("skyward/system-init", tools / "system-init")):
        require(cat(image, entry) == path.read_bytes(), f"incorrect {entry}")

    verify_properties(device, cat(stock, "prop.default"), cat(image, "prop.default"))
    certs = "system/etc/security/otacerts.zip"
    require(cat(image, certs) == cat(stock, certs), "stock OTA certificates changed")
    print("PASS:", device, cfg["stock"]["version"], "recovery, binaries, config, stock policy and local digest")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--device", required=True, choices=["songyuan", "houji", "nezha"])
    parser.add_argument("--stock", required=True, type=Path)
    parser.add_argument("--image", required=True, type=Path)
    parser.add_argument("--tools", required=True, type=Path)
    parser.add_argument("--config", type=Path)
    args = parser.parse_args()
    verify(args.device, args.stock, args.image, args.tools, args.config)
