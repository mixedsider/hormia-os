"""Build the bounded, public subset of an immutable three-dot comparison."""

from github_api import number, require, sha
from review_input import MAX_COUNT, MAX_INPUT, review_evidence
from review_protocol import encode

TYPES = {"040000": "tree", "100644": "blob", "100755": "blob",
         "120000": "blob", "160000": "commit"}


def tree(api, commit):
    obj = api.get("git/commits/" + commit)
    require(obj["sha"] == commit)
    root = sha(obj["tree"]["sha"])
    data = api.get(f"git/trees/{root}?recursive=1")
    require(data["sha"] == root and data["truncated"] is False and isinstance(data["tree"], list)
            and len(data["tree"]) < 100000)
    result, seen = {}, set()
    for item in data["tree"]:
        path, mode = item["path"], item["mode"]
        require(isinstance(path, str) and path and path not in seen and TYPES[mode] == item["type"])
        seen.add(path)
        oid = sha(item["sha"])
        if mode != "040000":
            result[path] = (mode, oid)
    return result


def comparison(api, review):
    diff = api.get(f"compare/{review.base}...{review.head}")
    merge = sha(diff["merge_base_commit"]["sha"])
    count = number(diff["total_commits"])
    require(diff["base_commit"]["sha"] == review.base and merge != review.head
            and diff["status"] == ("ahead" if merge == review.base else "diverged")
            and number(diff["ahead_by"]) == count < 250 and isinstance(diff["commits"], list)
            and len(diff["commits"]) == count and diff["commits"][-1]["sha"] == review.head
            and len({sha(c["sha"]) for c in diff["commits"]}) == count
            and isinstance(diff["files"], list) and len(diff["files"]) == review.changed < 300)
    return diff["files"], tree(api, merge), tree(api, review.head)


def build(api, review, *, on_excluded=None):
    """Optionally deliver fixed reasons to a local sink after snapshot validation."""
    rows, before, after = comparison(api, review)
    # No unreported changes, even if the API happens to return the expected count.
    remaining = {p for p in before.keys() | after.keys() if before.get(p) != after.get(p)}
    files = []
    exclusions = []
    added = deleted = 0
    data = {"base_sha": review.base, "head_sha": review.head, "base_docs": [], "files": files,
            "coverage": {"complete": False, "total_files": review.changed}}
    size = len(encode(data))
    for row in rows:
        path, status = row["filename"], row["status"]
        require(status in ("added", "modified", "removed", "renamed", "copied")
                and ("previous_filename" in row) == (status in ("renamed", "copied")))
        remaining.remove(path)
        left, right = before.get(path), after.get(path)
        require((left is not None) == (status in ("modified", "removed"))
                and (right is not None) == (status != "removed")
                and (right or left)[1] == sha(row["sha"]))
        if status in ("renamed", "copied"):
            old = row["previous_filename"]
            require(old in before)
            if status == "renamed":
                require(old not in after)
                remaining.remove(old)
        plus, minus = number(row["additions"], 0), number(row["deletions"], 0)
        require(max(plus, minus) <= MAX_COUNT and number(row["changes"], 0) == plus + minus)
        added += plus
        deleted += minus
        if (status not in ("added", "modified") or right[0] not in ("100644", "100755")
                or (left and left[0] != right[0])):
            exclusions.append("UNSUPPORTED_CHANGE")
            continue
        patch = row.get("patch")
        file = {"path": path, "status": status, "kind": "text",
                "patch": patch if isinstance(patch, str) else None,
                "additions": plus, "deletions": minus}
        # Reuse the engine's path, sensitivity, hunk, RIGHT and line-count checks
        # before even writing the candidate file to the runner's private input.
        _, reason = review_evidence(file)
        if reason is not None:
            exclusions.append(reason)
            continue
        cost = len(encode(file)) + int(bool(files))
        if size + cost > MAX_INPUT:
            exclusions.append("SNAPSHOT_TOO_LARGE")
            continue
        size += cost
        files.append(file)
    require(not remaining and (added, deleted) == (review.additions, review.deletions))
    data["coverage"]["complete"] = len(files) == review.changed
    if on_excluded is not None:
        for reason in exclusions:
            on_excluded(reason)
    return data
