#!/usr/bin/env python3
"""Download only the selected Xiaomi 18 series vendor_boot from Xiaomi's full OTA."""
import argparse
import time
from concurrent.futures import ThreadPoolExecutor
from http.client import HTTPException
from pathlib import Path
from urllib.request import Request, urlopen

from madrid_stock import DEFAULT, select_firmware, VENDOR, extract_payload, require

HOSTS = ("cdnorg.d.miui.com", "bn.d.miui.com")
CHUNK_SIZE = 2 * 1024 * 1024


def fetch_range(start, size, device=DEFAULT):
    stock = VENDOR[device]
    ota_path = stock["package"].removeprefix("https://cdnorg.d.miui.com/")
    ota_size = stock["ota_size"]
    end = start + size - 1
    for attempt in range(4):
        host = HOSTS[attempt % len(HOSTS)]
        request = Request(f"https://{host}/{ota_path}",
                          headers={"Range": f"bytes={start}-{end}", "Accept-Encoding": "identity"})
        try:
            with urlopen(request, timeout=45) as response:
                require(response.status == 206 and response.url.startswith("https://"),
                        "expected an HTTPS partial response")
                require(response.headers.get("Content-Range") == f"bytes {start}-{end}/{ota_size}",
                        "unexpected OTA byte range")
                data = response.read(size + 1)
                require(len(data) == size, "wrong OTA response length")
                return data
        except (OSError, HTTPException, ValueError) as error:
            if attempt == 3:
                raise
            print(f"{host}: {error}; retrying range {start}-{end}", flush=True)
            time.sleep(2 ** attempt)


def read_at(offset, size, device=DEFAULT):
    stock = VENDOR[device]
    require(0 <= offset < offset + size <= stock["payload_size"], "invalid payload range")

    def fetch_chunk(pos):
        return fetch_range(stock["payload_offset"] + offset + pos, min(CHUNK_SIZE, size - pos), device)

    # Bound concurrency and retry only a failed chunk, not the whole partition.
    with ThreadPoolExecutor(max_workers=4) as pool:
        return b"".join(pool.map(fetch_chunk, range(0, size, CHUNK_SIZE)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--device", choices=VENDOR, default=DEFAULT)
    parser.add_argument("--out", type=Path, required=True)
    args = select_firmware(parser)
    if args.out.exists():
        parser.error(f"refusing to overwrite {args.out}")
    stock = VENDOR[args.device]
    print(f"Reading {stock['name']} {stock['version']} metadata and vendor_boot from Xiaomi", flush=True)
    image = extract_payload(lambda offset, size: read_at(offset, size, args.device), args.device)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with args.out.open("xb") as output:
        output.write(image)
    print(f"Verified vendor_boot: {stock['sha256']}")


if __name__ == "__main__":
    main()
