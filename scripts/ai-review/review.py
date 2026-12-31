"""Review a trusted public PR snapshot and emit one safe JSON result."""

import io
import json
import os
import re
import stat
import sys

from openrouter import model_content, post, request_body, settings
from review_input import MAX_INPUT, assemble
from review_protocol import ReviewError, render, unwrap_model_content, validate_findings


def arguments(argv):
    if len(argv) != 6 or set(argv[::2]) != {"--input", "--head-sha", "--base-sha"}:
        raise ReviewError("INVALID_ARGUMENTS")
    args = dict(zip(argv[::2], argv[1::2]))
    head, base, source = args["--head-sha"], args["--base-sha"], args["--input"]
    if (not source or source.startswith("--") or head == base
            or any(not re.fullmatch("[a-f0-9]{40}", sha) or sha == "0" * 40
                   for sha in (head, base))):
        raise ReviewError("INVALID_ARGUMENTS")
    return head, base, source


def read_input(source, stdin):
    try:
        if source == "-":
            return stdin.read(MAX_INPUT + 1)
        fd = os.open(source, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, "rb") as stream:
            if not stat.S_ISREG(os.fstat(fd).st_mode):
                raise ReviewError("INVALID_INPUT")
            return stream.read(MAX_INPUT + 1)
    except (OSError, ValueError):
        raise ReviewError("INVALID_INPUT") from None


def run(argv, env, stdin):
    diagnostic = bool(argv) and argv[0] == "--diagnostic"
    if diagnostic:
        argv = argv[1:]
    head = total = None
    metrics = {}

    def with_diagnostics(exit_code, result):
        if diagnostic and metrics:
            result = {**result, "diagnostics": metrics}
        return exit_code, result

    try:
        head, base, source = arguments(argv)
        config = settings(env)
        snapshot = assemble(read_input(source, stdin), head, base)
        total = snapshot.total
        if not snapshot.files:
            return render("NO_REVIEWABLE_FILES", head, total)

        body = request_body(config, head, snapshot)
        metrics["reviewed_files"] = len(snapshot.files)
        content = model_content(post(config, body, metrics), metrics)
        try:
            findings = validate_findings(unwrap_model_content(content), head, snapshot.right, config.limit)
        except ReviewError:
            raise ReviewError("INVALID_SCHEMA") from None
        if not snapshot.complete:
            code = "INCOMPLETE_COVERAGE"
        elif not findings:
            code = "NO_FINDINGS"
        elif all(item.get("severity") == "P2" for item in findings):
            code = "P2_ONLY"
        else:
            code = "FINDINGS"
        return with_diagnostics(*render(code, head, total, len(snapshot.files), findings))
    except ReviewError as error:
        if diagnostic and error.receipt is not None:
            return with_diagnostics(4, error.receipt)
        return render(error.code, head, total)
    except Exception:
        # Exceptions can contain request headers, local paths or remote bodies.
        if diagnostic:
            return with_diagnostics(4, {"code": "INTERNAL_ERROR"})
        return render("INTERNAL_ERROR", head, total)


def main(argv, env, stdin):
    exit_code, result = run(argv, env, stdin)
    print(json.dumps(result, ensure_ascii=False, separators=(",", ":")))
    return exit_code


if __name__ == "__main__":
    if isinstance(sys.stdout, io.TextIOWrapper):
        sys.stdout.reconfigure(encoding="utf-8")
    sys.exit(main(sys.argv[1:], os.environ, sys.stdin.buffer))
