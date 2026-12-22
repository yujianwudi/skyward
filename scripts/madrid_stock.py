"""Read vendor_boot from a per-device pinned Xiaomi 18 series full OTA. Python 3.11+."""
import bz2
import hashlib
import lzma
import struct
import zipfile
from pathlib import Path
from typing import NamedTuple

import firmware_catalog as catalog
from firmware_catalog import require

VENDOR = {k: row for k, row in catalog.load(catalog.ROOT / catalog.MANIFEST).items()
          if row["partition"] == "vendor_boot"}


def select_firmware(parser):
    """Pin one command's selected stock before any OTA or partition is read."""
    parser.add_argument("--track", choices=catalog.LABELS, default="stable")
    parser.add_argument("--firmware", default="", help="exact current or archived OS version")
    args = parser.parse_args()
    key = args.device
    row = catalog.resolve(catalog.ROOT, key, args.track, args.firmware)
    catalog.validate_pin(key, args.track, row, VENDOR[key])
    VENDOR[key] = row
    return args


# Existing CLI invocations without --device still build the Pro Max.
DEFAULT = "madrid"
SIZE = 128 << 20


def verify_identity(device, props):
    """Check the hash-pinned ramdisk, never shorten OTA or user input versions."""
    row = VENDOR[device]
    version = row["version"].encode()
    accepted = {version}
    # Some verified China production ramdisks omit only the final "XM".
    if row["track"] == "stable" and version.endswith(b"CNXM"):
        accepted.add(version[:-2])

    def values(name):
        prefix = name + b"="
        return {line[len(prefix):] for line in props.splitlines() if line.startswith(prefix)}

    require(values(b"ro.product.system.device") == {device.encode()}, "wrong stock phone")
    require(values(b"ro.build.version.release_or_codename") == {b"17"}, "wrong Android release")
    builds = values(b"ro.build.version.incremental")
    require(len(builds) == 1 and builds <= accepted, "wrong stock build")
    for partition in (b"system", b"vendor", b"odm"):
        require(values(b"ro." + partition + b".build.version.incremental") == builds,
                "inconsistent stock build properties")


def checked(img, device=DEFAULT):
    stock = VENDOR[device]
    require(len(img) == SIZE == stock["mib"] << 20 and hashlib.sha256(img).hexdigest() == stock["sha256"],
            f"expected unmodified {stock['name']} {stock['version']} vendor_boot")
    return img


def _fields(data):
    """Protobuf fields used by the pinned update_engine manifest, in wire order."""
    pos, fields = 0, {}

    def varint():
        nonlocal pos
        value = 0
        for shift in range(0, 70, 7):
            require(pos < len(data), "truncated protobuf integer")
            byte = data[pos]
            pos += 1
            value |= (byte & 127) << shift
            if byte < 128:
                return value
        raise ValueError("invalid varint")

    while pos < len(data):
        tag = varint()
        wire = tag & 7
        if wire == 0:
            value = varint()
        else:
            require(wire in (1, 2, 5), "unsupported protobuf field")
            size = varint() if wire == 2 else {1: 8, 5: 4}[wire]
            require(size <= len(data) - pos, "truncated protobuf field")
            value = data[pos:pos + size]
            pos += size
        fields.setdefault(tag >> 3, []).append(value)
    return fields


RAW, BZ2, ZERO, XZ = 0, 1, 6, 8


class Operation(NamedTuple):
    kind: int
    offset: int
    length: int
    digest: bytes
    extents: list[tuple[int, int]]


class VendorLayoutError(ValueError):
    """Only locally generated operation diagnostics, never the download URL."""


def vendor_plan(part, block, data_size, name):
    """The same capability and layout checks run before selection and extraction."""
    try:
        return _vendor_plan(part, block, data_size, name)
    except ValueError as error:
        raise VendorLayoutError(str(error)) from error


def _vendor_plan(part, block, data_size, name):
    prefix = f"{name} vendor_boot: "
    require(block == 4096 and data_size >= 0 and 6 not in part and part.get(8),
            prefix + "缺少操作、块大小异常或依赖旧系统")
    plan, destinations = [], []
    first, end = None, 0
    for index, raw in enumerate(part[8]):
        where = f"{prefix}操作 {index}: "
        try:
            op = _fields(raw)
            kind, = op[1]
            require(isinstance(kind, int), where + "操作类型字段异常")
            require(kind in (RAW, BZ2, ZERO, XZ), where + f"不支持操作类型 {kind}")
            require(not op.get(4) and not op.get(5) and op.get(6), where + "依赖源块或缺少目标区段")
            extents = []
            for encoded in op[6]:
                extent = _fields(encoded)
                start, = extent.get(1, [0])
                count, = extent[2]
                require(isinstance(start, int) and isinstance(count, int) and
                        count > 0 and (start + count) * block <= SIZE, where + "目标区段越界")
                extents.append((start * block, count * block))
            destinations.extend(extents)
            offset, = op.get(2, [0])
            length, = op.get(3, [0])
            digest, = op.get(8, [b""])
            require(isinstance(offset, int) and isinstance(length, int) and isinstance(digest, bytes),
                    where + "操作字段格式异常")
            if kind == ZERO:
                require(length == 0 and digest in (b"", hashlib.sha256(b"").digest()), where + "清零操作含有数据")
            else:
                if first is None:
                    first = end = offset
                require(length > 0 and offset == end and offset + length <= data_size and len(digest) == 32,
                        where + "数据不连续、越界或缺少 SHA-256")
                end += length
                require(end - first <= SIZE * 2, where + "数据量异常")
                if kind == RAW:
                    require(length == sum(n for _, n in extents), where + "原始数据长度异常")
            plan.append(Operation(kind, offset, length, digest, extents))
        except (KeyError, IndexError, TypeError) as error:
            raise ValueError(where + "操作字段不完整") from error
    cursor = 0
    for start, count in sorted(destinations):
        require(start == cursor, prefix + "目标区段重叠或不连续")
        cursor += count
    require(cursor == SIZE, prefix + "未覆盖完整分区")
    return plan, first or 0, end - (first or 0)


def decode_operation(op, chunk, expected):
    require(hashlib.sha256(chunk).digest() == op.digest, "damaged vendor_boot operation")
    if op.kind == RAW:
        return chunk
    decoder = bz2.BZ2Decompressor() if op.kind == BZ2 else lzma.LZMADecompressor(format=lzma.FORMAT_XZ)
    try:
        data = decoder.decompress(chunk, max_length=expected + 1)
    except (OSError, EOFError, lzma.LZMAError) as error:
        raise ValueError("invalid compressed vendor_boot operation") from error
    require(len(data) == expected and decoder.eof and not decoder.unused_data, "bad operation size or trailing data")
    return data


def extract_payload(read_at, device=DEFAULT):
    """Read the pinned manifest and one contiguous span of vendor_boot data."""
    stock = VENDOR[device]
    metadata_size = stock["metadata_size"]
    header = read_at(0, metadata_size)
    require(hashlib.sha256(header).hexdigest() == stock["metadata_sha256"],
            f"metadata does not match {stock['name']} {stock['version']}")
    magic, version, length, signature = struct.unpack_from(">4sQQI", header)
    require((magic, version, length) == (b"CrAU", 2, metadata_size - 24), "bad payload header")
    manifest = _fields(header[24:])
    block = manifest[3][0]
    parts = [_fields(p) for p in manifest[13]]
    require(manifest.get(12, [0]) == [0] and manifest[3] == [4096] and not any(p[1] == [b"recovery"] for p in parts),
            "unexpected partition layout")
    part, = [p for p in parts if p[1] == [b"vendor_boot"]]
    target = _fields(part[7][0])
    require(target[1] == [SIZE] and target[2][0].hex() == stock["sha256"], "wrong partition")

    base = metadata_size + signature
    ops, first, size = vendor_plan(part, block, stock["payload_size"] - base, stock["name"])
    span = memoryview(read_at(base + first, size) if size else b"")
    require(len(span) == size, "short vendor_boot span")
    image = bytearray(SIZE)
    for op in ops:
        if op.kind == ZERO:
            continue  # Disjoint validated extents already contain zeroes.
        pos = op.offset - first
        data = decode_operation(op, span[pos:pos + op.length], sum(n for _, n in op.extents))
        cursor = 0
        for start, count in op.extents:
            image[start:start + count] = data[cursor:cursor + count]
            cursor += count
    return checked(bytes(image), device)


def extract(ota: Path, device=DEFAULT):
    with zipfile.ZipFile(ota) as archive:
        info = archive.getinfo("payload.bin")
        require(info.compress_type == zipfile.ZIP_STORED and info.file_size == VENDOR[device]["payload_size"],
                "unexpected payload size or compression; use the matching full OTA")
        with archive.open(info) as payload:
            def read_at(offset, size):
                payload.seek(offset)
                return payload.read(size)

            return extract_payload(read_at, device)
