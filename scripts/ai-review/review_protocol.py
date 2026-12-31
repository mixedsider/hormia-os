"""Closed JSON vocabulary and bounded safe prose shared by prompt, validator and renderer."""

import json
import math
import re
import unicodedata

MAX_SUMMARY = 400
MAX_MESSAGE = 300
MAX_HTTP_RESPONSE = 262144
MAX_MODEL_CONTENT = 65536
MAX_DECLARED_BYTES = 999999999999
MAX_USAGE_TOKENS = 1000000
MAX_RECEIVE_MS = 45000
FINISH_CODES = {
    "stop": "STOP", "length": "FINISH_LENGTH", "content_filter": "FINISH_FILTERED",
    "tool_calls": "FINISH_TOOL", "error": "FINISH_ERROR",
}
BASE_FINDING_KEYS = frozenset({"severity", "category", "remediation", "path", "line"})
JSON_FENCE = re.compile(r"```json\r?\n(.*)\r?\n```(?:\r?\n)?", re.DOTALL)

LONG_TOKEN = re.compile(r"[A-Za-z0-9_+/=-]{40,}")
BENIGN_LONG_IDENT = re.compile(
    r"(?:[a-z][a-z0-9]*(?:_[a-z0-9]+)+|[a-z][a-z0-9]*(?:[-/][a-z0-9]+)+)"
)
SENSITIVE = re.compile(r"""
    -----BEGIN | ssh-(?:rsa|ed25519|dss) | ecdsa-sha2 |
    (?<![A-Za-z0-9_])(?:gh[pousr]_|github_pat_|xox[baprs]-|AKIA|ASIA|AIza|glpat-|eyJ)[\w-]{5,} |
    (?<![A-Za-z0-9_])(?:[sr]k_(?:live|test)_|sk-(?:or-v1|proj|ant)-)[\w-]{8,} |
    (?<![A-Za-z0-9_])[sr]k[-_](?=[\w-]*[A-Z0-9])[\w-]{12,} |
    (?:api|access|private|signing)[_\ -]?key | password | passwd | secret | credential |
    authorization | bearer\s+ | (?:access|refresh|auth|session|id)[_\ -]?token |
    (?:^|[\W_])(?:token|pwd|cookie|session[_-]?id)\s*[:=]\s*["']?[\w.-]+ |
    비밀번호 | 인증키 |
    [\w.+-]@[\w.-] |
    (?:\+?\d{1,3}[\s.-]?)?(?:\(\d{2,4}\)|\d{2,4})[\s.-]\d{3,4}[\s.-]\d{4} |
    (?<!\d)\d{6}-[1-4]\d{6}(?!\d) | (?<!\d)01[016789]\d{7,8}(?!\d) | 주민등록번호 |
    (?:\d{1,3}\.){3}\d{1,3} |
    (?<![\w:])(?:(?:[a-f0-9]{1,4}:){2,7}|(?:[a-f0-9]{1,4})?::)[a-f0-9:]{1,32}(?![\w:]) |
    (?:https?|file|ssh|ftp):// | [a-z]:[\\/] | \\\\ | ~/ |
    /(?:home|Users|root|tmp|etc|var|opt|proc|run|mnt|srv|workspace|private|Volumes)/ |
    Binary\ files\ .* \ differ | GIT\ binary\ patch
""", re.I | re.M | re.X)

# Fixed public Korean remedies for verified finding categories.
ISSUES = {
    "crash": ("handle_error", "예외로 작업이 중단될 수 있습니다. 실패 경로를 처리하세요."),
    "incorrect_result": ("validate_input", "잘못된 결과가 나올 수 있습니다. 경계 입력을 검사하세요."),
    "data_loss": ("preserve_original", "자료가 손실될 수 있습니다. 성공을 확인할 때까지 원본을 보존하세요."),
    "duplicate_effect": ("enforce_idempotency", "작업이 중복 실행될 수 있습니다. 멱등성을 보장하세요."),
    "resource_limit": ("bound_work", "자원이 고갈될 수 있습니다. 처리량과 시간을 제한하세요."),
    "contract": ("restore_contract", "기존 호출자가 실패할 수 있습니다. 기존 계약을 복구하세요."),
    "security": ("private_review", ""),
    "privacy": ("private_review", ""),
}

OUTCOMES = {
    "NO_FINDINGS": ("PASS", 0, "중요 결함 없음 (PASS)"),
    "P2_ONLY": ("PASS", 0, "중요 결함 없음 (PASS) · 참고 사항만 있습니다."),
    "FINDINGS": ("FINDINGS", 1, "사람이 확인할 결함 후보가 있습니다."),
    "INCOMPLETE_COVERAGE": ("PARTIAL", 2, "일부만 검토했습니다. 빠진 범위는 사람이 확인하세요."),
    "NO_REVIEWABLE_FILES": ("PARTIAL", 2, "검토할 수 있는 변경이 없습니다."),
    "UNSAFE_CONTEXT": ("PARTIAL", 2, "기준 문서 확인이 필요해 검토를 보류했습니다."),
    "INPUT_TOO_LARGE": ("PARTIAL", 2, "입력 한도를 넘어 검토를 보류했습니다."),
    "REQUEST_TOO_LARGE": ("PARTIAL", 2, "요청 한도를 넘어 검토를 보류했습니다."),
    "DISABLED": ("SKIPPED", 3, "자동 검토가 비활성화되어 있습니다."),
}
ERRORS = {
    "INVALID_ARGUMENTS", "INVALID_CONFIG", "INVALID_INPUT", "TIMEOUT", "TRANSPORT_ERROR",
    "HTTP_ERROR", "HTTP_RESPONSE_TOO_LARGE", "MODEL_CONTENT_TOO_LARGE", "INVALID_RESPONSE", "INTERNAL_ERROR",
}
DIAGNOSTIC_CODES = ERRORS | {"INVALID_SCHEMA", "PROVIDER_ERROR"}
HTTP_STATUSES = (400, 401, 402, 403, 408, 429, 502, 503)
INVALID_RESPONSE_REASONS = frozenset({
    "HTTP_MEDIA_TYPE", "HTTP_ENCODING", "HTTP_FRAMING", "HTTP_BODY_LENGTH",
    "ENVELOPE_JSON", "ENVELOPE_SHAPE", "CHOICES_SHAPE", "CHOICE_SHAPE",
    "FINISH_LENGTH", "FINISH_FILTERED", "FINISH_TOOL", "FINISH_ERROR", "FINISH_UNKNOWN",
    "NATIVE_FINISH_UNKNOWN", "MESSAGE_SHAPE", "MESSAGE_REFUSAL", "MESSAGE_TOOL", "MESSAGE_CONTENT",
})


class ReviewError(Exception):
    """Only a fixed code crosses an error boundary."""

    def __init__(self, code, *, http_status=None, reason=None):
        if type(code) is not str or (code not in DIAGNOSTIC_CODES and code not in OUTCOMES):
            code = "INTERNAL_ERROR"
        self.code = "INVALID_RESPONSE" if code in ("INVALID_SCHEMA", "PROVIDER_ERROR") else code
        self.receipt: dict[str, str | int] | None = {"code": code} if code in DIAGNOSTIC_CODES else None
        if (self.receipt is not None and code == "HTTP_ERROR" and type(http_status) is int
                and http_status in HTTP_STATUSES):
            self.receipt["http_status"] = http_status
        if (self.receipt is not None and code == "INVALID_RESPONSE" and type(reason) is str
                and reason in INVALID_RESPONSE_REASONS):
            self.receipt["reason"] = reason


def safe_text(value):
    if any(c not in "\t\n" and unicodedata.category(c) in ("Cc", "Cf", "Co", "Cs", "Cn", "Zl", "Zp")
           for c in value):
        return False
    normalized = unicodedata.normalize("NFKC", value)
    if SENSITIVE.search(normalized):
        return False
    for match in LONG_TOKEN.finditer(normalized):
        if not BENIGN_LONG_IDENT.fullmatch(match.group(0)):
            return False
    return True


def validate_prose(value, max_len):
    if not isinstance(value, str):
        raise ReviewError("INVALID_RESPONSE")
    text = value.strip()
    if not text or len(text) > max_len:
        raise ReviewError("INVALID_RESPONSE")
    if any(unicodedata.category(c) in ("Cc", "Cf", "Co", "Cs", "Cn", "Zl", "Zp") for c in text):
        raise ReviewError("INVALID_RESPONSE")
    if any(token in text for token in ("@", "://", "<", ">", "```", "](", "![")):
        raise ReviewError("INVALID_RESPONSE")
    if not safe_text(text):
        raise ReviewError("INVALID_RESPONSE")
    return text


def _unique(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise ValueError
        obj[key] = value
    return obj


def _finite(number):
    value = float(number)
    if not math.isfinite(value):
        raise ValueError
    return value


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode()


def strict_json(raw, error="INVALID_RESPONSE"):
    try:
        text = raw.decode("utf-8") if isinstance(raw, bytes) else raw
        value = json.loads(text, object_pairs_hook=_unique, parse_float=_finite,
                           parse_constant=_finite)
        encode(value)  # Also reject unpaired surrogates in escaped keys and values.
        return value
    except (ValueError, RecursionError, OverflowError):
        raise ReviewError(error) from None


def fields(value, *names):
    return isinstance(value, dict) and value.keys() == set(names)


def unwrap_model_content(content):
    """Remove an exact whole-response wrapper; do not extract or repair JSON."""
    match = JSON_FENCE.fullmatch(content)
    return match[1] if match else content


def validate_findings(content, head, right, limit):
    message = strict_json(content)
    if not (isinstance(message, dict)
            and {"reviewed_sha", "findings"} <= message.keys() <= {"reviewed_sha", "findings", "summary"}
            and message["reviewed_sha"] == head
            and isinstance(message["findings"], list) and len(message["findings"]) <= limit):
        raise ReviewError("INVALID_RESPONSE")

    # Legacy model prose still has to pass the existing checks but is never published.
    if "summary" in message:
        validate_prose(message["summary"], MAX_SUMMARY)

    private = set()
    public = {}
    for item in message["findings"]:
        if not (isinstance(item, dict)
                and BASE_FINDING_KEYS <= item.keys() <= (BASE_FINDING_KEYS | {"message"})):
            raise ReviewError("INVALID_RESPONSE")
        path, line, category = item["path"], item["line"], item["category"]
        if not (item["severity"] in ("P0", "P1", "P2")
                and isinstance(category, str) and category in ISSUES
                and item["remediation"] == ISSUES[category][0]
                and isinstance(path, str) and path in right
                and type(line) is int and line in right[path]):
            raise ReviewError("INVALID_RESPONSE")
        if "message" in item:
            validate_prose(item["message"], MAX_MESSAGE)

        if item["remediation"] == "private_review":
            private.add(path)
        else:
            normalized = {
                "severity": item["severity"], "category": category,
                "remediation": item["remediation"], "path": path, "line": line,
            }
            key = (path, line, category)
            if key not in public or item["severity"] < public[key]["severity"]:
                public[key] = normalized

    result = [item for item in public.values() if item["path"] not in private]
    result.sort(key=lambda item: (item["severity"], item["path"], item["line"], item["category"]))
    if private:
        result.insert(0, {"category": "private_review"})
    return result


def render(code, head, total=None, reviewed=0, findings=None):
    status, exit_code, headline = OUTCOMES.get(
        code, ("ERROR", 4, "자동 검토에 실패했습니다. 사람이 직접 확인하세요.")
    )
    findings = findings or []
    summary = ""
    lines = [
        "<!-- hormia-ai-review-v1 -->", "Agent: hormia-ai-review", f"Reviewed-SHA: {head}",
        "", headline,
    ]
    if total is not None and reviewed > 0:
        coverage = f"검토 범위: {reviewed}/{total}개 파일"
        lines.append(coverage)
        if not any(item["category"] == "private_review" for item in findings):
            summary = f"판정: {status} · {coverage} · 공개 지적: {len(findings)}건"
    if summary:
        lines.extend(["", "### 리뷰 요약", summary])
    if findings:
        lines.extend(["", "### 발견 사항"])
        for item in findings:
            if item["category"] == "private_review":
                lines.append("- 민감한 사항은 사람이 비공개로 검토하세요.")
            else:
                location = f"`{item['path']}:{item['line']}`"
                priority = "P2 (참고)" if item["severity"] == "P2" else item["severity"]
                detail = ISSUES[item["category"]][1]
                lines.append(f"- {priority} {location} {detail}")
    lines.append("\n이 결과는 독립된 사람의 검토와 승인을 대신하지 않습니다.")
    return exit_code, {
        "status": status, "code": code, "reviewed_sha": head,
        "summary": summary,
        "comment": "\n".join(lines) if head else None, "findings": findings,
        "coverage": {
            "complete": status in ("PASS", "FINDINGS"),
            "total_files": total, "reviewed_files": reviewed,
        },
    }
