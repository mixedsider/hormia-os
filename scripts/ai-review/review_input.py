"""Assemble public data and RIGHT evidence from a bounded trusted snapshot only."""

import re
import unicodedata
from collections import deque
from dataclasses import dataclass

from review_protocol import ReviewError, fields, strict_json

MAX_INPUT = 262144
MAX_PATCH = 16384
MAX_DOC = 8192
MAX_COUNT = 2147483647

BASE_DOCS = {
    "AGENTS.md", "CONTRIBUTING.md", "GOVERNANCE.md",
    "docs/principles/constitution.md", "docs/principles/development.md",
    "docs/development/agent-review.md",
}
ROOT_FILES = {"README.md", "AGENTS.md", "CONTRIBUTING.md", "GOVERNANCE.md", "Cargo.toml"}
SUFFIXES = {"src": {"rs"}, "docs": {"md"}, "scripts": {"py", "sh"},
            "tests": {"rs", "py", "sh", "md"}}
PATH = re.compile(r"(?:[A-Za-z0-9][A-Za-z0-9_-]*/)+[A-Za-z0-9][A-Za-z0-9_-]*\.[a-z]+")
RISKY_NAME = re.compile(
    r"secret|credent|password|passwd|token|private|api[_-]?key|id[_-]?(?:rsa|ed25519)|"
    r"(?:^|[/_-])(?:env|keys?|auth|secrets?|ssh|pem|pii|users?|customer|backup|dump|logs?)"
    r"(?=[./_-]|$)", re.I
)
SENSITIVE = re.compile(r"""
    -----BEGIN | ssh-(?:rsa|ed25519|dss) | ecdsa-sha2 |
    (?:gh[pousr]_|github_pat_|[sr]k[-_]|xox[baprs]-|AKIA|ASIA|AIza|glpat-|eyJ)[\w-]{5,} |
    (?:api|access|private|signing)[_\ -]?key | password | passwd | secret | credential |
    authorization | bearer\s+ | (?:access|refresh|auth|session|id)[_\ -]?token |
    (?:^|[\W_])(?:token|pwd|cookie|session[_-]?id)(?:[\W_]|$) |
    [A-Za-z0-9_+/=-]{40,} | 비밀번호 | 인증키 |
    [\w.+-]@[\w.-] | (?:\d[.()\ -]{0,3}){8}\d | 주민등록번호 |
    (?:\d{1,3}\.){3}\d{1,3} |
    (?<![\w:])(?:(?:[a-f0-9]{1,4}:){2,7}|(?:[a-f0-9]{1,4})?::)[a-f0-9:]{1,32}(?![\w:]) |
    (?:https?|file|ssh|ftp):// | [a-z]:[\\/] | \\\\ | ~/ |
    /(?:home|Users|root|tmp|etc|var|opt|proc|run|mnt|srv|workspace|private|Volumes)/ |
    Binary\ files\ .* \ differ | GIT\ binary\ patch
""", re.I | re.M | re.X)


def safe_text(value):
    if any(c not in "\t\n" and unicodedata.category(c) in ("Cc", "Cf", "Co", "Cs", "Cn", "Zl", "Zp")
           for c in value):
        return False
    return not SENSITIVE.search(unicodedata.normalize("NFKC", value))


def safe_path(path):
    if path in ROOT_FILES:
        return True
    return (len(path) <= 180 and PATH.fullmatch(path)
            and path.rsplit(".", 1)[1] in SUFFIXES.get(path.split("/", 1)[0], ())
            and not RISKY_NAME.search(path) and safe_text(path))


# A zero-length range is anchored immediately *after* start. Track both cursors
# as numbers of lines already consumed, including unchanged gaps between hunks.
NUMBER = r"(0|[1-9][0-9]{0,9})"
HUNK = re.compile(rf"@@ -{NUMBER}(?:,{NUMBER})? \+{NUMBER}(?:,{NUMBER})? @@(?: .*)?")
NO_NEWLINE = r"\ No newline at end of file"


def review_evidence(file):
    """Return RIGHT lines and the first fixed exclusion reason, never input text."""
    if file["kind"] != "text" or file["status"] not in ("added", "modified"):
        return set(), "UNSUPPORTED_CHANGE"
    if not safe_path(file["path"]):
        return set(), "PATH_POLICY"
    patch = file.get("patch")
    if not patch:
        return set(), "PATCH_MISSING"
    if len(patch.encode()) > MAX_PATCH:
        return set(), "PATCH_TOO_LARGE"
    if not safe_text(patch):
        return set(), "TEXT_POLICY"
    right = _parse_right_lines(file, patch)
    if right is None:
        return set(), "PATCH_INVALID"
    return right, None if right else "NO_RIGHT_LINES"


def _parse_right_lines(file, patch):
    old = new = added = deleted = 0
    right = set()
    rows = deque(patch.removesuffix("\n").split("\n"))
    at_eof = False
    while rows:
        match = HUNK.fullmatch(rows.popleft())
        if at_eof or not match:
            return None
        start, before, target, after = (int(n) if n is not None else 1 for n in match.groups())
        left = start - (before != 0)
        pos = target - (after != 0)
        if (left < old or left - old != pos - new or left + before > MAX_COUNT
                or pos + after > MAX_COUNT or (file["status"] == "added" and (before or left))):
            return None
        old, new = left, pos
        changes = added + deleted
        while before or after:
            row = rows.popleft() if rows else ""
            if (not row or row[0] not in " +-"
                    or row.startswith(("--- ", "+++ ", "---\t", "+++\t"))):
                return None
            if row[0] != "+":
                before -= 1
                old += 1
            if row[0] != "-":
                after -= 1
                new += 1
            if before < 0 or after < 0:
                return None
            if row[0] == "+":
                added += 1
                right.add(new)
            elif row[0] == "-":
                deleted += 1
            if rows and rows[0] == NO_NEWLINE:
                # This side must end here. A final deletion may still be
                # followed by the replacement lines on the RIGHT.
                if before or (row[0] != "-" and after):
                    return None
                rows.popleft()
                at_eof = True
        if changes == added + deleted:
            return None
    if added != file["additions"] or deleted != file["deletions"]:
        return None
    return right


def right_lines(file):
    return review_evidence(file)[0]


@dataclass
class Snapshot:
    total: int
    complete: bool
    files: list
    docs: list
    right: dict


def _count(value):
    return type(value) is int and 0 <= value <= MAX_COUNT


def _string(value):
    return isinstance(value, str) and bool(value.strip())


def assemble(raw, head, base):
    if len(raw) > MAX_INPUT:
        raise ReviewError("INPUT_TOO_LARGE")
    obj = strict_json(raw, "INVALID_INPUT")
    if not (fields(obj, "head_sha", "base_sha", "coverage", "files", "base_docs")
            and obj["head_sha"] == head and obj["base_sha"] == base
            and isinstance(obj["files"], list) and isinstance(obj["base_docs"], list)):
        raise ReviewError("INVALID_INPUT")
    coverage = obj["coverage"]
    if not (fields(coverage, "complete", "total_files")
            and type(coverage["complete"]) is bool and _count(coverage["total_files"])
            and coverage["total_files"] >= len(obj["files"])):
        raise ReviewError("INVALID_INPUT")

    seen = set()
    for doc in obj["base_docs"]:
        if not (fields(doc, "path", "content") and _string(doc["path"])
                and doc["path"] in BASE_DOCS and doc["path"] not in seen
                and _string(doc["content"])):
            raise ReviewError("INVALID_INPUT")
        seen.add(doc["path"])
        if len(doc["content"].encode()) > MAX_DOC or not safe_text(doc["content"]):
            raise ReviewError("UNSAFE_CONTEXT")

    seen.clear()
    files, right = [], {}
    for file in obj["files"]:
        if not isinstance(file, dict):
            raise ReviewError("INVALID_INPUT")
        file.setdefault("patch", None)
        if not (fields(file, "path", "status", "kind", "patch", "additions", "deletions")
                and all(_string(file[key]) for key in ("path", "status", "kind"))
                and _count(file["additions"]) and _count(file["deletions"])
                and (file["patch"] is None or isinstance(file["patch"], str))
                and file["path"] not in seen):
            raise ReviewError("INVALID_INPUT")
        path = file["path"]
        seen.add(path)
        lines = right_lines(file)
        if lines:
            files.append({"path": path, "patch": file["patch"]})
            right[path] = lines
    total = coverage["total_files"]
    complete = coverage["complete"] and len(files) == total and total > 0
    return Snapshot(total, complete, files, obj["base_docs"], right)
