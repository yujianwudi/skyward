#!/usr/bin/env python3
"""Offline verification of the Xiaomi 18 series vendor_boot layout and injected files."""
import argparse
import hashlib
import struct
import runpy
from pathlib import Path

from madrid_stock import DEFAULT, SIZE, VENDOR, checked, require, select_firmware, verify_identity
from verify_recovery import verify_properties
from firmware_catalog import image_config
import tomllib

ROOT = Path(__file__).resolve().parents[1]
packer = runpy.run_path(str(ROOT / "scripts/build-madrid.py"))


def digest(b):
    return hashlib.sha256(b).hexdigest()


def inspect(img):
    require(len(img) == SIZE and img[:8] == b"VNDRBOOT", "not a full vendor_boot")
    require(struct.unpack_from("<II", img, 8) == (4, 4096), "bad version or pages")
    align = lambda n: (n + 4095) & ~4095
    header, dtb = struct.unpack_from("<II", img, 2096)
    table, count, entry, config = struct.unpack_from("<IIII", img, 2112)
    # DTB size varies by model and firmware; the checked stock image is
    # authoritative. The full header, DTB and bootconfig are compared below.
    require((header, table, count, entry) == (2128, 324, 3, 108) and dtb > 0 and config > 0, "layout changed")
    size, = struct.unpack_from("<I", img, 24)
    r = align(header)
    d = r + align(size)
    t = d + align(dtb)
    b = t + align(table)
    require(b + config <= SIZE - 64, "sections outside image")
    frames, identity = [], []
    end = 0
    for i, wanted in enumerate((1, 2, 0)):
        at = t + entry * i
        n, pos, kind = struct.unpack_from("<III", img, at)
        require(kind == wanted and pos == end and n > 0, "invalid fragment order")
        require(img[at + 12:at + 44].split(bytes(1))[0] == (b"", b"recovery", b"16K")[i], "wrong fragment")
        end = pos + n
        frames.append(img[r + pos:r + end])
        identity.append(img[at + 8:at + entry])
    require(end == size, "fragment table does not cover the ramdisk")
    magic, major, minor, length, off, vsize = struct.unpack_from(">4sIIQQQ", img, SIZE - 64)
    require((magic, major, minor, length, off, vsize) == (b"AVBf", 1, 0, align(b + config), align(b + config), 640),
            "invalid AVB footer")
    meta = bytearray(img[off:off + vsize])
    require(meta[:4] == b"AVB0" and not any(meta[12:20]) and not any(meta[28:32]), "unexpected vbmeta type")
    tag, following, covered = struct.unpack_from(">QQQ", meta, 256)
    require((tag, following, covered) == (2, 192, length), "invalid hash descriptor")
    require(meta[280:312].rstrip(b"\0") == b"sha256" and meta[388:399] == b"vendor_boot", "incorrect partition hash")
    h = hashlib.sha256(meta[399:431])
    h.update(img[:length])
    require(h.digest() == meta[431:463], "local AVB digest mismatch")
    require(not any(img[off + vsize:-64]), "unexpected trailer data")
    meta[272:280] = bytes(8)
    meta[431:463] = bytes(32)
    entries = packer["parse"](packer["unframe"](frames[1]))
    files = {name.decode(): (h["mode"], body) for h, name, body in entries}
    require(len(files) == len(entries) and entries[-1][1] == b"TRAILER!!!", "bad cpio names or trailer")
    fixed = (img[:24], img[28:header], identity, frames[0], frames[2], img[d:d + dtb], img[b:b + config], meta)
    return fixed, files, length, len(frames[1])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--device", choices=VENDOR, default=DEFAULT)
    parser.add_argument("--stock", required=True, type=Path)
    parser.add_argument("--image", required=True, type=Path)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/aarch64-linux-android/release/skyward")
    parser.add_argument("--system-init", type=Path, default=ROOT / "target/system-init/aarch64-linux-android/release/system-init")
    args = select_firmware(parser)
    stock, old, _, _ = inspect(checked(args.stock.read_bytes(), args.device))
    image = args.image.read_bytes()
    actual, files, body, rec = inspect(image)
    require(actual == stock, "stock header, non-recovery content, or AVB properties changed")
    expected = {
        "skyward/device.toml": ROOT / "devices" / f"{args.device}.toml",
        "skyward/system-init": args.system_init,
        "system/bin/recovery": args.binary,
        "system/etc/init/skyward-mtp.rc": ROOT / "crates/skyward-pack/src/mtp.rc",
        "system/etc/task_profiles.json": ROOT / "crates/skyward-pack/src/task_profiles.json",
    }
    for font in ["MiSansVF.ttf", "KirkMono-Regular.ttf", "KirkMono-OFL.txt"]:
        expected["skyward/" + font] = ROOT / "resources/fonts" / font
    links = {"system/bin/" + name for name in ("7za", "avbctl", "resetprop", "unzip", "zstd")}
    for name, file in expected.items():
        wanted = file.read_bytes()
        if name == "skyward/device.toml":
            row = VENDOR[args.device]
            wanted = image_config(wanted.decode(), row).encode()
            actual_pin = tomllib.loads(files[name][1].decode())["image_base"]
            require(actual_pin == {k: row[k] for k in ("version", "track", "partition", "sha256")},
                    "embedded vendor_boot firmware identity mismatch")
        require(files[name][1] == wanted, "content differs: " + name)
    for name in links:
        require(files[name] == (0o120777, b"recovery"), "wrong link: " + name)
    for name in ("system/bin/recovery", "skyward/system-init"):
        require(files[name][0] == 0o100755, "not executable: " + name)
    for name in ("system/bin/linker64", "system/lib64/libdl.so", "system/lib64/libm.so", "system/lib64/libc.so"):
        require(name in files, "runtime file missing: " + name)
    allowed = set(expected) | links | {"skyward", "prop.default"}
    require(set(files) == set(old) | allowed, "unexpected file list")
    for name in set(old) - allowed:
        require(files[name] == old[name], "stock file changed: " + name)
    row = VENDOR[args.device]
    verify_properties(args.device, old["prop.default"][1], files["prop.default"][1])
    certs = "system/etc/security/otacerts.zip"
    require(files[certs] == old[certs], "stock OTA certificates changed")
    verify_identity(args.device, files["prop.default"][1])
    print("PASS:", row["name"], row["version"], "vendor_boot v4", len(image), "bytes")
    print("PASS: PLATFORM, 16K, DTB, bootconfig, table identities, AVB properties and rollback index preserved")
    print("PASS: local AVB SHA-256 descriptor (algorithm NONE, not a manufacturer signature)")
    print("PASS: recovery LZ4", rec, "bytes;", len(files), "cpio entries; binaries/config/fonts/helpers match")
    print("body:", body, "bytes; free before reserved footer pages:", SIZE - body - 8192)
    print("image sha256:", digest(image))


if __name__ == "__main__":
    main()
