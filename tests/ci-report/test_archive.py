import io
import json
from pathlib import Path
import stat
import struct
import sys
import unittest
import warnings
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/ci-report"))
import report

HEAD = "b" * 40
ROW = dict(kind="rust", name="cargo_built_binary", status="passed")
DATA = dict(version=1, run_id=81, run_attempt=2, head_sha=HEAD, tests=[ROW])
RAW = json.dumps(DATA).encode()


class Stream(io.BytesIO):
    def seek(self, *args):
        raise io.UnsupportedOperation()


def archive(raw=RAW, name="report.json", *, extra=False, stream=False,
            method=zipfile.ZIP_DEFLATED, mode=stat.S_IFREG):
    output = Stream() if stream else io.BytesIO()
    with zipfile.ZipFile(output, "w") as z:
        info = zipfile.ZipInfo(name)
        info.external_attr = (mode | 0o600) << 16
        z.writestr(info, raw, compress_type=method)
        if extra:
            with warnings.catch_warnings():
                warnings.simplefilter("ignore", UserWarning)
                z.writestr(extra, b"ignored")
    return output.getvalue()


class Archives(unittest.TestCase):
    def read(self, value):
        return report.read_archive(value, 81, 2, HEAD)

    def reject(self, *values):
        for i, value in enumerate(values):
            with self.subTest(i=i), self.assertRaises(ValueError):
                self.read(value)

    def test_normal_stream_or_stored(self):
        for method in [zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED]:
            for stream in [True, False]:
                self.assertEqual(self.read(archive(method=method, stream=stream)),
                                 {("rust", "cargo_built_binary"): "passed"})

    def test_paths_links_duplicates_and_size(self):
        self.reject(*(archive(name=name) for name in
                      ["../report.json", "/report.json", "dir/report.json", "C:\\report.json",
                       "Report.json", "report.json/", "x.py", "report.json.bak"]))
        self.reject(archive(extra="report.json"), archive(extra="script"),
                    archive(mode=stat.S_IFLNK), archive(mode=stat.S_IFIFO),
                    archive(method=zipfile.ZIP_BZIP2),
                    archive(RAW + b" " * (128 * 1024)), b"Z" * (256 * 1024 + 1))

    def test_truncation_encryption_and_inconsistent_headers(self):
        original = archive()
        directory = original.index(b"PK\x01\x02")
        encrypted = bytearray(original)
        encrypted[6] |= 1
        encrypted[directory + 8] |= 1
        corrupt = bytearray(original)
        corrupt[45] ^= 1
        self.reject(b"", b"junk", original[:-1], b"x" + original, original + b"x",
                    bytes(corrupt), bytes(encrypted),
                    original.replace(b"report.json", b"REPORT.JSON", 1),
                    original.replace(b"report.json", b"report\x00json"))
        disguised = bytearray(archive(RAW + b"x" * 5000))
        for offset in (14, disguised.index(b"PK\x01\x02") + 16):
            struct.pack_into("<I", disguised, offset, zipfile.crc32(RAW))
            struct.pack_into("<I", disguised, offset + 8, len(RAW))
        self.reject(bytes(disguised))

    def test_json_duplicates_utf8_and_unexpected_data(self):
        self.reject(*(archive(value) for value in [
            b'{"version":1,' + RAW[1:], RAW.replace(b'"kind":', b'"kind":"rust","kind":'),
            RAW + b'{}', b'[]', b'\xff', b'null', b'NaN', b'[' * 2000 + b']' * 2000,
        ]))

    def test_exact_provenance_types_and_names(self):
        invalid = [
            dict(version=True), dict(version=1.0), dict(run_id="81"), dict(run_id=82),
            dict(run_attempt=1), dict(run_attempt=2.0), dict(head_sha="c" * 40),
            dict(head_sha=None), dict(pr=3), dict(tests={}), dict(tests=[ROW, ROW]),
            dict(tests=[dict(ROW, name=f"a{i}") for i in range(513)]),
        ]
        for bad in [dict(name="a" * 161), dict(name="test @someone"), dict(name="a\n"),
                    dict(name="a/b"), dict(name=1), dict(kind=[]), dict(status=True),
                    dict(status="success"), dict(log="diagnostic"), dict(kind="shell"),
                    dict(kind="harness", name="empty", status="ignored")]:
            invalid.append(dict(tests=[dict(ROW, **bad)]))
        self.reject(*(archive(json.dumps(dict(DATA, **change)).encode()) for change in invalid))
