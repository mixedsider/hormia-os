"""Bounded v1 report shared by the PR collector and the trusted reader."""
from collections import Counter
import io
import json
from pathlib import Path
import re
import stat
import struct
import zipfile
import zlib

MAX_ZIP = 256 * 1024
MAX_JSON = 128 * 1024
MAX_TESTS = 512
NAMES = {
    "rust": re.compile(r"[A-Za-z_]\w*(?:::[A-Za-z_]\w*)*", re.ASCII),
    "harness": re.compile(r"[a-z][a-z0-9-]*"),
}
STATUSES = ("passed", "failed", "ignored")


def require(condition):
    if not condition:
        raise ValueError("Invalid CI report input")


def number(value):
    require(type(value) is int and 0 < value < 2**63)
    return value


def sha(value):
    require(isinstance(value, str) and re.fullmatch("[a-f0-9]{40}", value))
    return value


def decode(raw):
    def unique(pairs):
        result = {}
        for key, value in pairs:
            require(key not in result)
            result[key] = value
        return result

    def reject(_):
        raise ValueError("Unexpected JSON constant")

    return json.loads(raw.decode("utf-8"), object_pairs_hook=unique, parse_constant=reject)


def validate(data, run_id, attempt, head):
    require(type(data) is dict and data.keys() ==
            {"version", "run_id", "run_attempt", "head_sha", "tests"})
    require(number(data["version"]) == 1 and number(data["run_id"]) == run_id
            and number(data["run_attempt"]) == attempt and sha(data["head_sha"]) == head)
    rows = data["tests"]
    require(type(rows) is list and len(rows) <= MAX_TESTS)
    results = {}
    for row in rows:
        require(type(row) is dict and row.keys() == {"kind", "name", "status"})
        kind, name, status = row["kind"], row["name"], row["status"]
        require(type(kind) is str and kind in NAMES and type(name) is str
                and len(name) <= 160 and NAMES[kind].fullmatch(name))
        require(status in STATUSES and not (kind == "harness" and status == "ignored"))
        require((kind, name) not in results)
        results[kind, name] = status
    return results


def member(raw, info, directory):
    # Accept only the one-file ZIP layout used by upload-artifact. ZipExtFile
    # alone can silently truncate a stream to a forged uncompressed size.
    name = b"report.json"
    require(not info.extra and not info.comment and info.volume == 0)
    require(raw[directory + 46:] == name + struct.pack(
        "<4s4H2IH", b"PK\x05\x06", 0, 0, 1, 1, 46 + len(name), directory, 0))
    signature, flags, method, crc, size, length, namesize, extra = struct.unpack_from(
        "<4s2xHH4xIIIHH", raw)
    require(signature == b"PK\x03\x04" and flags == info.flag_bits
            and method == info.compress_type and namesize == len(name) and extra == 0)
    start = 30 + len(name)
    end = start + info.compress_size
    require(raw[30:start] == name and end <= directory)
    expected = (info.CRC, info.compress_size, info.file_size)
    if flags & 8:  # streamed upload with a trailing data descriptor
        require((crc, size, length) == (0, 0, 0))
        require(raw[end:directory] == struct.pack("<4sIII", b"PK\x07\x08", *expected))
    else:
        require(end == directory and (crc, size, length) == expected)
    content = raw[start:end]
    if method == zipfile.ZIP_DEFLATED:
        inflater = zlib.decompressobj(-zlib.MAX_WBITS)
        content = inflater.decompress(content, MAX_JSON + 1)
        require(inflater.eof and not inflater.unused_data)
    require(len(content) == info.file_size and zlib.crc32(content) == info.CRC)
    return content


def read_archive(raw, run_id, attempt, head):
    require(0 < len(raw) <= MAX_ZIP)
    try:
        with zipfile.ZipFile(io.BytesIO(raw)) as archive:
            info, = archive.infolist()
            require(info.orig_filename == "report.json" and info.header_offset == 0)
            require(stat.S_IFMT(info.external_attr >> 16) in (0, stat.S_IFREG))
            require(not info.external_attr & 16 and not info.flag_bits & ~0x808)
            require(info.compress_type in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED))
            require(0 < info.file_size <= MAX_JSON and 0 < info.compress_size <= MAX_ZIP)
            content = member(raw, info, archive.start_dir)
        return validate(decode(content), run_id, attempt, head)
    except (zipfile.BadZipFile, NotImplementedError, struct.error, zlib.error, RecursionError) as exc:
        raise ValueError("Invalid CI report archive") from exc


def read_catalog(raw):
    data = decode(raw)
    require(type(data) is dict and data.keys() == NAMES.keys())
    labels = {}
    for kind, entries in data.items():
        require(type(entries) is dict and entries)
        for name, text in entries.items():
            require(len(name) <= 160 and NAMES[kind].fullmatch(name))
            require(type(text) is str and re.fullmatch(r"[가-힣A-Za-z0-9 ,·()]{1,120}", text)
                    and re.search("[가-힣]", text))
            labels[kind, name] = text
    require(len(labels) <= MAX_TESTS)
    return labels


def catalog():
    path = Path(__file__).resolve().parents[2] / "tests/catalog/ci-report.json"
    return read_catalog(path.read_bytes())


def advisory(results):
    lines = ["### 개별 시험 · 비신뢰 참고 자료",
             "PR 코드가 작성한 결과입니다. 필수 검사 판정에는 위의 GitHub 기록을 사용하세요.", ""]
    if not results:
        return "\n".join(lines + ["이 시도의 개별 시험 결과를 확인할 수 없습니다."])

    labels = catalog()
    lines += ["| 구분 | 통과 | 실패 | 무시 | 미관측 | 미등록 |",
              "| --- | ---: | ---: | ---: | ---: | ---: |"]
    for kind, title in (("rust", "Rust"), ("harness", "하네스")):
        counts = Counter(status for key, status in results.items() if key[0] == kind)
        missing = sum(k[0] == kind for k in labels.keys() - results.keys())
        unknown = sum(k[0] == kind for k in results.keys() - labels.keys())
        lines.append(f"| {title} | {counts['passed']} | {counts['failed']} | "
                     f"{counts['ignored']} | {missing} | {unknown} |")
    lines += ["", "미관측은 목록에 있지만 결과가 없는 시험입니다. "
              "미등록은 결과 수에 포함하되 이름은 공개하지 않습니다."]
    for status, title in (("failed", "실패"), ("ignored", "무시"), ("passed", "통과")):
        rows = [f"| {title} | `{key[1]}` | {description} |"
                for key, description in labels.items() if results.get(key) == status]
        if rows:
            lines += ["", f"<details><summary>등록 시험 {title} {len(rows)}건</summary>", "",
                      "| 결과 | 시험 | 확인하는 동작 |", "| --- | --- | --- |",
                      *rows, "", "</details>"]
    return "\n".join(lines)
