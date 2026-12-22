#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Build a Skyward vendor_boot image for the Xiaomi 18 series.

These phones have no recovery partition: Skyward runs from the recovery ramdisk
fragment inside vendor_boot.  This script takes the stock vendor_boot.img of
the matching system build, injects the built Skyward programs, the device
configuration and the fonts into that fragment, and rebuilds the AVB footer.

It is based on the packing work of Skyward (GPL-3.0-or-later, Kirk Lin) and
this fork's madrid bring-up.  It needs Python 3.11+ and the lz4 package:
    pip install lz4
"""

import argparse
import hashlib
import struct
import sys
import tomllib
from firmware_catalog import image_config
from madrid_stock import DEFAULT, SIZE, VENDOR, checked, extract, require, select_firmware, verify_identity
from pathlib import Path

try:
    import lz4.block
except ImportError:  # pragma: no cover
    sys.exit("build-madrid.py needs the Python lz4 package: pip install lz4")

BLK = 8 << 20
PAGE = 4096
FOOTER_LEN = 64
AL = lambda n: (n + PAGE - 1) // PAGE * PAGE


def parse(d):
    """Parse a newc cpio archive into [header, name, body] entries."""
    i, out = 0, []
    while i + 110 <= len(d) and d[i:i + 6] == b"070701":
        f = lambda o: int(d[i + o:i + o + 8], 16)
        h = dict(
            ino=f(6), mode=f(14), uid=f(22), gid=f(30), nlink=f(38), mtime=f(46),
            size=f(54), devmaj=f(62), devmin=f(70), rdevmaj=f(78), rdevmin=f(86),
            namesize=f(94), check=f(102),
        )
        name = d[i + 110:i + 110 + h["namesize"] - 1]
        s = i + 110 + h["namesize"]
        s += (4 - s % 4) % 4
        body = d[s:s + h["size"]]
        i = s + h["size"]
        i += (4 - i % 4) % 4
        out.append([h, name, body])
        if name == b"TRAILER!!!":
            break
    return out


def build_cpio(ents):
    o = bytearray()
    for h, name, body in ents:
        h["size"] = len(body)
        h["namesize"] = len(name) + 1
        o += b"070701" + (
            "%08x%08x%08x%08x%08x%08x%08x%08x%08x%08x%08x%08x%08x" % (
                h["ino"], h["mode"], h["uid"], h["gid"], h["nlink"], h["mtime"],
                h["size"], h["devmaj"], h["devmin"], h["rdevmaj"], h["rdevmin"],
                h["namesize"], h["check"],
            )
        ).encode()
        o += name + b"\0"
        o += b"\0" * ((4 - len(o) % 4) % 4)
        o += body
        o += b"\0" * ((4 - len(o) % 4) % 4)
    return bytes(o)


def lz4_legacy(data):
    out = bytearray(struct.pack("<I", 0x184C2102))
    for i in range(0, len(data), BLK):
        c = lz4.block.compress(data[i:i + BLK], store_size=False, mode="high_compression", compression=12)
        out += struct.pack("<I", len(c)) + c
    return bytes(out)


def unframe(d):
    """Decode within one table entry; do not read into the next ramdisk."""
    require(d[:4] == b"\x02\x21\x4c\x18", "not a legacy LZ4 fragment")
    p, parts = 4, []
    while p < len(d):
        n, = struct.unpack_from("<I", d, p)
        p += 4
        if n == 0 and p == len(d):
            break
        require(0 < n <= BLK + BLK // 255 + 16 and p + n <= len(d), "bad LZ4 block")
        parts.append(lz4.block.decompress(d[p:p + n], uncompressed_size=BLK))
        p += n
    return b"".join(parts)


def write_new(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("xb") as out:
        out.write(data)


def ent(name, mode, body, ino):
    return [
        dict(
            ino=ino, mode=mode, uid=0, gid=0, nlink=1, mtime=0, size=len(body),
            devmaj=0, devmin=0, rdevmaj=0, rdevmin=0, namesize=len(name) + 1, check=0,
        ),
        name.encode(),
        body,
    ]


def main():
    root = Path(__file__).resolve().parent.parent
    ap = argparse.ArgumentParser(
        description="Build a Skyward vendor_boot image for the Xiaomi 18 series.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    ap.add_argument("--device", choices=VENDOR, default=DEFAULT)
    source = ap.add_mutually_exclusive_group(required=True)
    source.add_argument("--stock", type=Path, help="matching stock vendor_boot.img")
    source.add_argument("--ota", type=Path, help="matching local full OTA zip")
    ap.add_argument("--save-stock", type=Path, help="save a verified stock copy for rollback")
    ap.add_argument("--binary", type=Path,
                    default=root / "target/aarch64-linux-android/release/skyward",
                    help="built skyward recovery binary")
    ap.add_argument("--system-init", type=Path,
                    default=root / "target/system-init/aarch64-linux-android/release/system-init",
                    help="built static system-init binary")
    ap.add_argument("--config", type=Path,
                    help="device configuration")
    ap.add_argument("--font-dir", type=Path, default=root / "resources/fonts",
                    help="directory with MiSansVF.ttf, KirkMono-Regular.ttf and KirkMono-OFL.txt")
    ap.add_argument("--out", type=Path,
                    help="output image")
    args = select_firmware(ap)
    stock = VENDOR[args.device]
    args.config = args.config or root / "devices" / f"{args.device}.toml"
    args.out = args.out or root / "target" / f"skyward-{args.device}.img"

    for output in (args.out, args.save_stock):
        if output is not None and output.exists():
            sys.exit(f"refusing to overwrite {output}")
    if args.save_stock and args.save_stock.resolve() == args.out.resolve():
        sys.exit("stock copy and output must use different paths")

    for label, path in (
        ("stock input", args.ota or args.stock),
        ("skyward binary", args.binary),
        ("system-init binary", args.system_init),
        ("device configuration", args.config),
    ):
        if not path.is_file():
            sys.exit("missing %s: %s" % (label, path))

    img = extract(args.ota, args.device) if args.ota else checked(args.stock.read_bytes(), args.device)
    require(struct.unpack_from("<II", img, 8) == (4, PAGE), "expected vendor_boot v4, page 4096")
    if args.save_stock:
        write_new(args.save_stock, img)
    if img[:8] != b"VNDRBOOT":
        sys.exit("%s is not a vendor_boot image" % args.stock)
    part = len(img)

    rsize, = struct.unpack("<I", img[24:28])
    hsize, dsize = struct.unpack("<II", img[2096:2104])
    tsize, tnum, tes, bcfg = struct.unpack("<IIII", img[2112:2128])
    r = AL(hsize)
    d = AL(r + rsize)
    t = AL(d + dsize)
    b = AL(t + tsize)

    require((hsize, tsize, tnum, tes) == (2128, 324, 3, 108) and dsize > 0 and bcfg > 0
            and b + bcfg <= len(img) - FOOTER_LEN, "unsupported vendor_boot layout")
    offs, lens, types, names = [], [], [], []
    for i in range(tnum):
        sz, off, typ = struct.unpack_from("<III", img, t + i * tes)
        nm = img[t + i * tes + 12:t + i * tes + 44].split(b"\0")[0].decode("latin-1")
        require(sz > 0 and off == sum(lens) and off + sz <= rsize, "invalid fragment bounds")
        names.append(nm)
        lens.append(sz)
        offs.append(off)
        types.append(typ)
    print("stock fragments:", list(zip(names, types, lens, offs)))
    if 2 not in types:
        sys.exit("this vendor_boot has no recovery fragment (type 2)")
    rec = types.index(2)
    require(sum(lens) == rsize and types == [1, 2, 0] and names == ["", "recovery", "16K"], "unexpected table")
    rec_cpio = unframe(img[r + offs[rec]:r + offs[rec] + lens[rec]])
    print("recovery ramdisk: %d bytes compressed, %d bytes cpio" % (lens[rec], len(rec_cpio)))

    # Rollback index, as the AVB footer of the stock image records it.
    fo = len(img) - FOOTER_LEN
    if img[fo:fo + 4] != b"AVBf":
        sys.exit("no AVB footer in the stock vendor_boot")
    vbm = struct.unpack(">Q", img[fo + 20:fo + 28])[0]
    if img[vbm:vbm + 4] != b"AVB0":
        sys.exit("the AVB footer does not point at a vbmeta header")
    rollback = struct.unpack(">Q", img[vbm + 112:vbm + 120])[0]
    print("stock vbmeta at %d, rollback_index=%d" % (vbm, rollback))

    ents = parse(rec_cpio)
    require(ents and ents[-1][1] == b"TRAILER!!!", "incomplete ramdisk")
    byname = {e[1]: e for e in ents}
    require(len(byname) == len(ents), "duplicate stock cpio name")
    require(b"service recovery /system/bin/recovery" in byname[b"system/etc/init/hw/init.rc"][2],
            "stock init does not start the expected binary")
    for needed in (b"system/bin/recovery", b"prop.default"):
        if needed not in byname:
            sys.exit("the stock recovery ramdisk has no %s" % needed.decode())

    sky = args.binary.read_bytes()
    sysinit = args.system_init.read_bytes()
    for program in (sky, sysinit):
        require(program[:6] == b"\x7fELF\x02\x01" and program[18:20] == b"\xb7\x00", "expected ARM64 ELF")
    fonts = {
        "skyward/" + f: (args.font_dir / f).read_bytes()
        for f in ("MiSansVF.ttf", "KirkMono-Regular.ttf", "KirkMono-OFL.txt")
    }
    cfg = image_config(args.config.read_text(encoding="utf-8"), stock).encode("utf-8")
    identity = tomllib.loads(cfg.decode("utf-8"))["device"]
    require(identity["codename"] == args.device and identity["model"] == stock["name"].replace("小米", "Xiaomi"),
            "wrong device config")
    tprof = (root / "crates/skyward-pack/src/task_profiles.json").read_bytes()
    mtprc = (root / "crates/skyward-pack/src/mtp.rc").read_bytes()

    byname[b"system/bin/recovery"][2] = sky
    byname[b"system/bin/recovery"][0]["mode"] = 0o100755
    props = byname[b"prop.default"][2]
    verify_identity(args.device, props)
    # Preserve each version's stock ADB and OTA policy, including the Pro Max.
    drop = {b"ro.build.version.release", b"ro.build.version.security_patch", b"ro.vendor.build.security_patch"}
    byname[b"prop.default"][2] = b"".join(line for line in props.splitlines(keepends=True)
                                         if line.partition(b"=")[0] not in drop)

    new, ino = [ent("skyward", 0o40755, b"", 900000)], 900001
    for nm, mode, body in (
        ("skyward/system-init", 0o100755, sysinit),
        ("skyward/device.toml", 0o100644, cfg),
    ):
        new.append(ent(nm, mode, body, ino))
        ino += 1
    for nm, body in fonts.items():
        new.append(ent(nm, 0o100644, body, ino))
        ino += 1
    if b"system/etc/task_profiles.json" not in byname:
        new.append(ent("system/etc/task_profiles.json", 0o100644, tprof, ino))
        ino += 1
    new.append(ent("system/etc/init/skyward-mtp.rc", 0o100644, mtprc, ino))
    ino += 1
    for cmd in ("7za", "avbctl", "resetprop", "unzip", "zstd"):
        p = ("system/bin/" + cmd).encode()
        if p in byname:
            byname[p][2] = b"recovery"
            byname[p][0]["mode"] = 0o120777
        else:
            new.append(ent("system/bin/" + cmd, 0o120777, b"recovery", ino))
            ino += 1

    out_ents, done = [], False
    for e in ents:
        if e[1] == b"TRAILER!!!" and not done:
            out_ents.extend(new)
            done = True
        out_ents.append(e)

    frames = [img[r + offs[i]:r + offs[i] + lens[i]] for i in range(tnum)]
    frames[rec] = lz4_legacy(build_cpio(out_ents))
    newlens = [len(f) for f in frames]
    newoffs, acc = [], 0
    for length in newlens:
        newoffs.append(acc)
        acc += length
    table = bytearray(img[t:t + tsize])
    for i in range(tnum):
        struct.pack_into("<II", table, i * tes, newlens[i], newoffs[i])

    hdr = bytearray(img[:hsize])
    struct.pack_into("<I", hdr, 24, acc)
    image = bytearray(hdr)
    for blob in (b"".join(frames), img[d:d + dsize], bytes(table), img[b:b + bcfg]):
        image += b"\0" * (AL(len(image)) - len(image))
        image += blob
    # Stock rounds the last section to a full page as well.
    image += b"\0" * (AL(len(image)) - len(image))
    image = bytes(image)
    print("image body:", len(image), "recovery LZ4:", newlens[rec])

    # The pinned stock footer has an unsigned local vbmeta (algorithm NONE).
    # Retain its fingerprint property, flags, salt and rollback metadata.
    # This is NOT a manufacturer signature or a replacement for a locked chain.
    length, = struct.unpack_from(">Q", img, fo + 28)
    vbmeta = bytearray(img[vbm:vbm + length])
    require(struct.unpack_from(">Q", vbmeta, 12)[0] == 0 and
            struct.unpack_from(">I", vbmeta, 28)[0] == 0, "unexpected signed footer")
    desc = 256 + struct.unpack_from(">Q", vbmeta, 96)[0]
    require(struct.unpack_from(">Q", vbmeta, desc)[0] == 2 and
            vbmeta[desc + 24:desc + 56].rstrip(b"\0") == b"sha256" and
            struct.unpack_from(">III", vbmeta, desc + 56) == (11, 32, 32) and
            vbmeta[desc + 132:desc + 143] == b"vendor_boot", "unexpected AVB hash descriptor")
    salt = vbmeta[desc + 143:desc + 175]
    struct.pack_into(">Q", vbmeta, desc + 16, len(image))
    vbmeta[desc + 175:desc + 207] = hashlib.sha256(salt + image).digest()

    voff = AL(len(image))
    if voff + AL(len(vbmeta)) + PAGE > part:
        sys.exit("the patched vendor_boot does not fit in %d bytes" % part)
    final = bytearray(image)
    final += b"\0" * (voff - len(final)) + vbmeta
    final += b"\0" * (part - FOOTER_LEN - len(final))
    final += b"AVBf" + struct.pack(">II", 1, 0) + struct.pack(">QQQ", len(image), voff, len(vbmeta))
    final += b"\0" * (part - len(final))
    if len(final) != part:
        sys.exit("internal size error")

    require(len(final) == SIZE, "partition size mismatch")
    write_new(args.out, final)
    print("vbmeta %d bytes at %d" % (len(vbmeta), voff))
    print("wrote", args.out)
    print("sha256:", hashlib.sha256(final).hexdigest())


if __name__ == "__main__":
    main()
