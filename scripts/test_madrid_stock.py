"""Offline regression tests for the per-device vendor_boot OTA reader."""
import bz2
import hashlib
import io
import lzma
import struct
import unittest
from unittest.mock import patch

import fetch_madrid as fetch
import madrid_stock as stock
from madrid_stock import DEFAULT, VENDOR, extract_payload


def varint(number):
    data = bytearray()
    while number >= 128:
        data.append((number & 127) | 128)
        number >>= 7
    return bytes(data) + bytes([number])


def field(key, value):
    if isinstance(value, bytes):
        return varint(key * 8 + 2) + varint(len(value)) + value
    return varint(key * 8) + varint(value)


def response(data=b"abc", status=206, span="10-12"):
    result = io.BytesIO(data)
    result.url = "https://cdnorg.d.miui.com/test.zip"
    result.status = status
    result.headers = {"Content-Range": f"bytes {span}/{VENDOR[DEFAULT]['ota_size']}"}
    return result


class MadridReaderTests(unittest.TestCase):
    def test_ramdisk_region_alias_is_narrow_and_consistent(self):
        key = "venice"
        row = dict(VENDOR[key], track="stable", version="OS4.0.6.0.XEQCNXM")
        version = row["version"].encode()
        short = version[:-2]

        def props(value):
            data = b"ro.product.system.device=venice\nro.build.version.release_or_codename=17\n"
            return data + b"".join(b"ro." + partition + b"build.version.incremental=" + value + b"\n"
                                   for partition in (b"", b"system.", b"vendor.", b"odm.", b""))

        with patch.dict(VENDOR, {key: row}):
            stock.verify_identity(key, props(version))
            stock.verify_identity(key, props(short))
            for bad in (props(short[:-2]), props(short.replace(b"XEQ", b"XFR")),
                        props(short.replace(b".6.", b".7.")), props(short).replace(b"venice", b"hongkong"),
                        props(short).replace(short, version, 1), props(short).replace(b"ro.odm.", b"ro.other."),
                        props(short) + b"ro.build.version.incremental=" + version):
                with self.assertRaises(ValueError):
                    stock.verify_identity(key, bad)
        with patch.dict(VENDOR, {key: dict(row, track="beta")}), self.assertRaises(ValueError):
            stock.verify_identity(key, props(short))

    def test_range_and_mirror_retry(self):
        with patch.object(fetch.time, "sleep"), patch.object(
            fetch, "urlopen", side_effect=[TimeoutError(), response()]
        ) as open_url:
            self.assertEqual(fetch.fetch_range(10, 3), b"abc")
        for call, host in zip(open_url.call_args_list, fetch.HOSTS, strict=True):
            request = call.args[0]
            self.assertEqual(request.host, host)
            self.assertEqual(request.get_header("Range"), "bytes=10-12")

    def test_reject_full_file_wrong_range_and_truncation(self):
        for args in ({"status": 200}, {"span": "11-13"}, {"data": b"ab"}, {"data": b"abcd"}):
            with self.subTest(args=args), patch.object(fetch.time, "sleep"), patch.object(
                fetch, "urlopen", side_effect=lambda *a, **kw: response(**args)
            ), self.assertRaises(ValueError):
                fetch.fetch_range(10, 3)

    def test_payload_offsets_and_last_short_chunk(self):
        def read(start, length, device):
            pos = start - VENDOR[device]["payload_offset"]
            return bytes(range(pos, pos + length))

        with patch.object(fetch, "CHUNK_SIZE", 3), patch.object(fetch, "fetch_range", read):
            for device, row in VENDOR.items():
                self.assertEqual(fetch.read_at(5, 7, device), bytes(range(5, 12)))
                with self.assertRaises(ValueError):
                    fetch.read_at(row["payload_size"] - 1, 2, device)

    def test_bad_metadata_stops_before_partition_read(self):
        def read(offset, size):
            self.assertEqual((offset, size), (0, VENDOR[device]["metadata_size"]))
            return bytes(size)

        for device in VENDOR:
            with self.subTest(device=device), self.assertRaisesRegex(ValueError, "metadata"):
                extract_payload(read, device)

    def test_raw_compressed_zero_and_scattered_extents_share_a_verified_plan(self):
        block = 4096
        data = bytearray()
        ops = []

        def add(kind, chunk, *extents):
            op = field(1, kind)
            if chunk:
                op += field(2, len(data)) + field(3, len(chunk)) + field(8, hashlib.sha256(chunk).digest())
                data.extend(chunk)
            for start, count in extents:
                op += field(6, field(1, start) + field(2, count))
            ops.append(op)

        add(stock.RAW, b"a" * block + b"c" * block, (0, 1), (2, 1))
        add(stock.ZERO, b"", (4, 252))
        add(stock.BZ2, bz2.compress(b"b" * block), (1, 1))
        add(stock.XZ, lzma.compress(b"d" * block), (3, 1))
        expected = b"".join(bytes([letter]) * block for letter in b"abcd") + bytes(252 * block)
        digest = hashlib.sha256(expected).digest()
        part = (field(1, b"vendor_boot") + field(7, field(1, len(expected)) + field(2, digest))
                + b"".join(field(8, op) for op in ops))
        manifest = field(3, block) + field(13, part)
        header = struct.pack(">4sQQI", b"CrAU", 2, len(manifest), 1) + manifest
        payload = bytearray(header + b"!" + data)
        row = dict(VENDOR[DEFAULT], mib=1, payload_size=len(payload), metadata_size=len(header),
                   metadata_sha256=hashlib.sha256(header).hexdigest(), sha256=digest.hex())

        def read(start, length):
            return bytes(payload[start:start + length])

        with patch.object(stock, "SIZE", len(expected)), patch.dict(VENDOR, {DEFAULT: row}):
            self.assertEqual(extract_payload(read), expected)
            payload[-1] ^= 1
            with self.assertRaisesRegex(ValueError, "damaged"):
                extract_payload(read)
            payload[-1] ^= 1
            with patch.object(stock, "decode_operation", side_effect=lambda op, chunk, count: bytes(count)), \
                    self.assertRaisesRegex(ValueError, "unmodified"):
                extract_payload(read)

    def test_overlapping_out_of_bounds_or_incomplete_operations_fail_preflight(self):
        def zero(start, count):
            return field(1, stock.ZERO) + field(6, field(1, start) + field(2, count))

        blocks = stock.SIZE // 4096
        for ops in [[zero(0, 1), zero(0, blocks)], [zero(0, 1)], [zero(0, blocks + 1)],
                    [field(1, 127)], [field(1, stock.RAW)], []]:
            with self.subTest(ops=ops), self.assertRaises(ValueError):
                stock.vendor_plan({8: ops}, 4096, 100, "test")

    def test_device_specific_url_and_total(self):
        for device, row in VENDOR.items():
            reply = response()
            reply.headers["Content-Range"] = f"bytes 10-12/{row['ota_size']}"
            with patch.object(fetch, "urlopen", return_value=reply) as open_url:
                self.assertEqual(fetch.fetch_range(10, 3, device), b"abc")
                self.assertEqual(open_url.call_args.args[0].full_url, row["package"])


if __name__ == "__main__":
    unittest.main()
