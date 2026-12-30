"""Entry point for the trusted workflow_run jobs."""

import os
import subprocess
import sys
from pathlib import Path

# The engine step's launcher removes its step secret from the inherited
# environment before loading any repository modules. Only the child gets it.
CLI_KEY = (os.environ.pop("OPENROUTER_API_KEY", None)
           if __name__ == "__main__" and sys.argv[1:] == ["engine"] else None)

HERE = Path(__file__).resolve().parent
ENGINE = HERE.parent / "ai-review"
sys.path[:0] = [str(HERE), str(ENGINE), str(HERE.parent / "agent-policy")]

from github_api import GitHub, number, require, sha
from reservation import confirm, reserve
from review_input import assemble
from review_protocol import (DIAGNOSTIC_CODES, HTTP_STATUSES, INVALID_RESPONSE_REASONS,
                             ReviewError, encode, render, strict_json, validate_findings)
from snapshot import build
from source import LABEL, MARKER, bot, context, verify


ENGINE_ANNOTATIONS = frozenset(
    DIAGNOSTIC_CODES | {"PROCESS_ERROR"}
    | {f"INVALID_RESPONSE:{reason}" for reason in INVALID_RESPONSE_REASONS}
    | {f"HTTP_ERROR:{status}" for status in HTTP_STATUSES}
)


def output(env, name, value):
    with open(env["GITHUB_OUTPUT"], "a", encoding="ascii") as stream:
        print(f"{name}={value}", file=stream)


def local(env, suffix):
    tag = sha(env["RESERVATION_SHA"])
    return Path(env["RUNNER_TEMP"]) / f'hormia-{env["GITHUB_RUN_ID"]}-{tag}.{suffix}'


def checked_result(status, result, data, limit):
    """Re-render from verified evidence. Never publish arbitrary process output."""
    head = data["head_sha"]
    snapshot = assemble(encode(data), head, data["base_sha"])
    require(number(status, 0) <= 2 and result["reviewed_sha"] == head)
    items = result["findings"]
    require(isinstance(items, list) and len(items) <= limit)
    private = [{"category": "private_review"}]
    public = items[1:] if items[:1] == private else items
    payload = {"reviewed_sha": head, "findings": public}
    # Require the canonical findings, not merely valid model input. Legacy free prose is not canonical.
    require(public == validate_findings(encode(payload), head, snapshot.right, limit))
    reviewed = len(snapshot.files)
    if not reviewed:
        code = "NO_REVIEWABLE_FILES"
        require(not items)
    elif result["code"] in ("REQUEST_TOO_LARGE", "UNSAFE_CONTEXT"):
        code, reviewed = result["code"], 0
        require(not items)
    elif not snapshot.complete:
        code = "INCOMPLETE_COVERAGE"
    elif not items:
        code = "NO_FINDINGS"
    elif all(item.get("severity") == "P2" for item in items):
        code = "P2_ONLY"
    else:
        code = "FINDINGS"
    exit_code, expected = render(code, head, snapshot.total, reviewed, items)
    require(status == exit_code and encode(result) == encode(expected))
    return expected["comment"]


def failure_label(result):
    if type(result) is not dict:
        return "PROCESS_ERROR"
    code = result.get("code")
    if type(code) is not str or code not in DIAGNOSTIC_CODES:
        return "PROCESS_ERROR"
    if result.keys() == {"code"}:
        return code
    reason = result.get("reason")
    if (code == "INVALID_RESPONSE" and result.keys() == {"code", "reason"}
            and type(reason) is str and reason in INVALID_RESPONSE_REASONS):
        return f"INVALID_RESPONSE:{reason}"
    status = result.get("http_status")
    if (code == "HTTP_ERROR" and result.keys() == {"code", "http_status"}
            and type(status) is int and status in HTTP_STATUSES):
        return f"HTTP_ERROR:{status}"
    return "PROCESS_ERROR"


def run_engine(env, limit, key):
    if key is None or {"GH_TOKEN", "GITHUB_TOKEN", "OPENROUTER_API_KEY"}.intersection(env):
        return "INVALID_CONFIG"
    try:
        raw = local(env, "input").read_bytes()
        data = strict_json(raw)
        head = sha(data["head_sha"])
        event = strict_json(Path(env["GITHUB_EVENT_PATH"]).read_bytes())
        require(data["base_sha"] == env["GITHUB_SHA"] and event["workflow_run"]["head_sha"] == head)
    except (KeyError, OSError, TypeError, ValueError, ReviewError):
        return "INVALID_INPUT"
    child = {"AI_REVIEW_ENABLED": "true", "AI_REVIEW_MODEL": env.get("AI_REVIEW_MODEL", ""),
             "AI_REVIEW_EFFORT": env.get("AI_REVIEW_EFFORT", "medium"),
             "AI_REVIEW_MAX_FINDINGS": str(limit), "OPENROUTER_API_KEY": key}
    # Create before launch. Timeout, crash and malformed responses all spend this attempt.
    try:
        with local(env, "result").open("xb") as stream:
            try:
                process = subprocess.run(
                    [sys.executable, "-E", "-S", "-B", str(ENGINE / "review.py"),
                     "--diagnostic", "--input", "-", "--head-sha", head,
                     "--base-sha", data["base_sha"]],
                    input=raw, env=child, timeout=45, stdout=subprocess.PIPE,
                    stderr=subprocess.DEVNULL)
            except subprocess.TimeoutExpired:
                return "TIMEOUT"
            status = process.returncode
            require(type(status) is int and status in (0, 1, 2, 4))
            result = strict_json(process.stdout)
            if status == 4:
                return failure_label(result)
            checked_result(status, result, data, limit)
            stream.write(encode([status, result]))
    except Exception:
        return "PROCESS_ERROR"


def publish(api, env, review, limit):
    data = strict_json(local(env, "input").read_bytes())
    require(data["head_sha"] == review.head and data["base_sha"] == review.base
            and data["coverage"]["total_files"] == review.changed)
    code, result = strict_json(local(env, "result").read_bytes())
    body = checked_result(code, result, data, limit)
    route = f"issues/{review.number}"
    pending = (f"{MARKER}\nAgent: hormia-ai-review\nTarget-SHA: {review.head}\n\n"
               "자동 검토 결과가 없으면 사람이 직접 확인하세요.")
    posted = api.post(route + "/comments", {"body": pending})
    require(bot(posted["user"]) and posted["body"] == pending)
    comment_id = number(posted["id"])
    require(verify(api, env, comment=(comment_id, pending)) == review)
    confirm(api, review, env, env["RESERVATION_SHA"])
    updated = api.update_comment(comment_id, body)
    require(number(updated["id"]) == comment_id and bot(updated["user"]) and updated["body"] == body)
    expected = (comment_id, body)
    require(verify(api, env, comment=expected) == review)
    confirm(api, review, env, env["RESERVATION_SHA"])
    labels = api.post(route + "/labels", {"labels": [LABEL]}, expected=200)
    require(isinstance(labels, list) and any(label["name"] == LABEL for label in labels))
    require(verify(api, env, comment=expected, labeled=True) == review)


def execute(stage, env, key):
    try:
        context(env)
    except (KeyError, TypeError, ValueError):
        if stage == "engine":
            return "INVALID_INPUT"
        raise
    setting = env.get("AI_REVIEW_MAX_FINDINGS", "5")
    require(setting in ("1", "2", "3", "4", "5"))
    if stage == "engine":
        return run_engine(env, int(setting), key)
    require(key is None)

    api = GitHub(env["GH_TOKEN"])
    review = verify(api, env)
    if stage == "identify":
        output(env, "pr", review.number)
        return
    require(str(review.number) == env["VERIFIED_PR"])
    if stage == "reserve":
        output(env, "tag", reserve(api, review, env))
        return
    confirm(api, review, env, env["RESERVATION_SHA"])
    if stage == "prepare":
        data = build(api, review)
        require(verify(api, env) == review)
        confirm(api, review, env, env["RESERVATION_SHA"])
        with local(env, "input").open("xb") as stream:
            stream.write(encode(data))
    elif stage == "publish":
        publish(api, env, review, int(setting))
    else:
        raise ValueError


def main(stage, env, *, key=None):
    if env.get("AI_REVIEW_ENABLED", "false") == "false":
        return 0
    try:
        require(env["AI_REVIEW_ENABLED"] == "true")
        clean = dict(env)
        injected = clean.pop("OPENROUTER_API_KEY", None)
        require(key is None or injected is None)
        failure = execute(stage, clean, key if key is not None else injected)
        if failure is None:
            return 0
    except Exception:
        # Inputs, request bodies and remote exceptions must never reach the log.
        failure = "INVALID_CONFIG"
    print("AI review stopped. Manual review required.")
    if stage == "engine":
        label = failure if type(failure) is str and failure in ENGINE_ANNOTATIONS else "PROCESS_ERROR"
        print(f"::error::{label}")
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1], os.environ, key=CLI_KEY))
