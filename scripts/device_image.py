#!/usr/bin/env python3
"""Select the exact stock partition, then pack and validate a phone image.

For upstream phones not present in the six-device catalog, use the upstream
skyward-pack commands and their unmodified defaults.
"""
import argparse
from contextlib import contextmanager
import hashlib
from pathlib import Path
import re
import subprocess
import sys
import tempfile

import firmware_catalog as catalog
from firmware_catalog import ROOT, require


def run(*args):
    subprocess.run(args, cwd=ROOT, check=True)


def profile(device, track="stable", version=""):
    require(re.fullmatch(r"[a-z0-9_]+", device), "invalid device name")
    path = ROOT / "devices" / f"{device}.toml"
    cfg = catalog.load(path)
    require(cfg["device"]["codename"] == device, "device profile mismatch")
    if device not in catalog.SUFFIXES:
        require(track == "stable" and not version, "no catalog for this device")
        return path, None
    stable = catalog.load(ROOT / catalog.MANIFEST)[device]
    row = catalog.resolve(ROOT, device, track, version)
    catalog.validate_pin(device, track, row, stable)
    require(row["name"].replace("小米", "Xiaomi") == cfg["device"]["model"], "model mismatch")
    if row["partition"] == "vendor_boot":
        require("stock" not in cfg, "vendor_boot cannot use a standalone recovery")
    else:
        require(cfg.get("stock") == stock_fields(stable), "stable [stock] and catalog disagree")
    return path, row


def stock_fields(row):
    return dict(version=row["version"], package=row["package"], recovery=row["sha256"])


@contextmanager
def build_config(path, row):
    """Generate a job-local config. Never edit the tracked stable profile."""
    if row is None or row["partition"] == "vendor_boot":
        yield path
        return
    text = path.read_text(encoding="utf-8")
    if row["track"] != "stable" or catalog.load(path)["stock"]["version"] != row["version"]:
        text, count = re.subn(r"(?m)^\[stock\]\nversion = .+\npackage = .+\nrecovery = .+$",
                              lambda _: "[stock]\n" + catalog.encode(stock_fields(row)).rstrip(), text)
        require(count == 1, "missing stock section")
    with tempfile.TemporaryDirectory(prefix="skyward-profile-") as tmp:
        target = Path(tmp) / path.name
        target.write_text(catalog.image_config(text, row), encoding="utf-8")
        yield target


def check_stock(path, row):
    require(path.stat().st_size == row["mib"] << 20, "incorrect stock length")
    with path.open("rb") as data:
        require(hashlib.file_digest(data, "sha256").hexdigest() == row["sha256"], "incorrect stock digest")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("step", choices=("info", "fetch", "pack"))
    parser.add_argument("--device", required=True)
    parser.add_argument("--track", choices=catalog.LABELS, default="stable")
    parser.add_argument("--firmware", default="")
    parser.add_argument("--tools", type=Path, default=Path("tools"))
    parser.add_argument("--stock", type=Path, default=Path("stock/stock.img"))
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    path, row = profile(args.device, args.track, args.firmware)
    tools, stock = args.tools.resolve(), args.stock.resolve()
    packer = tools / "skyward-pack"
    if args.step == "info":
        if row is None:
            run(packer, "stock", "--config", path)
            print("partition=recovery")
        else:
            print(f"partition={row['partition']}\nversion={row['version']}\nrecovery={row['sha256']}")
        return
    vendor = row is not None and row["partition"] == "vendor_boot"
    if vendor:
        pin = ["--device", args.device, "--track", args.track, "--firmware", row["version"]]
    with build_config(path, row) as config:
        if args.step == "fetch":
            require(not stock.exists(), "stock file already exists")
            if vendor:
                run(sys.executable, "scripts/fetch_madrid.py", *pin, "--out", stock)
            else:
                run(packer, "stock", "--config", config, "--out", stock)
            if row is not None:
                check_stock(stock, row)
            return
        if not args.out or args.out.exists():
            parser.error("pack requires a new --out path")
        if row is not None:
            check_stock(stock, row)
        out = args.out.resolve()
        out.parent.mkdir(parents=True, exist_ok=True)
        programs = ["--binary", tools / "skyward", "--system-init", tools / "system-init"]
        with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
            image = Path(tmp) / out.name
            if vendor:
                run(sys.executable, "scripts/build-madrid.py", *pin, "--stock", stock, *programs, "--out", image)
                run(sys.executable, "scripts/verify-madrid.py", *pin, "--stock", stock, *programs, "--image", image)
            else:
                policy = ["--keep-stock-policy"] if row is not None else []
                run(packer, "recovery", *policy, "--stock", stock, *programs, "--config", config,
                    "--font", "resources/fonts/MiSansVF.ttf", "--mono", "resources/fonts/KirkMono-Regular.ttf",
                    "--mono-license", "resources/fonts/KirkMono-OFL.txt", "--out", image)
                if row is not None:
                    from verify_recovery import verify
                    verify(args.device, stock, image, tools, config)
            # No partially built image is exposed, and no existing file is replaced.
            out.hardlink_to(image)


if __name__ == "__main__":
    main()
