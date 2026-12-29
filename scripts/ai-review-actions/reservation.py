"""The sole contents writer. An existing ref never confers permission to call."""

from dataclasses import asdict

from github_api import REPO_ID, require, sha
from review_protocol import encode


def binding(review, env):
    name = f"hormia-ai-review-reservations/{REPO_ID}/{review.number}"
    message = encode({"version": 1, "repo": REPO_ID, "publisher_run": int(env["GITHUB_RUN_ID"]),
                      "publisher_attempt": 1, "source_attempt": 1, **asdict(review)}).decode() + "\n"
    return name, message


def check_ref(ref, name, tag):
    require(ref["ref"] == "refs/tags/" + name and ref["object"]["type"] == "tag"
            and ref["object"]["sha"] == tag)


def check_tag(obj, name, message, base):
    require(obj["tag"] == name and obj["message"] == message
            and obj["object"]["type"] == "commit" and obj["object"]["sha"] == base)
    return sha(obj["sha"])


def confirm(api, review, env, tag):
    name, message = binding(review, env)
    check_ref(api.get("git/ref/tags/" + name), name, sha(tag))
    require(check_tag(api.get("git/tags/" + tag), name, message, review.base) == tag)


def reserve(api, review, env):
    name, message = binding(review, env)
    obj = api.post("git/tags", {"tag": name, "message": message, "object": review.base, "type": "commit"})
    tag = check_tag(obj, name, message, review.base)
    # A failed or lost create must never be recovered by reading an existing ref.
    created = api.post("git/refs", {"ref": "refs/tags/" + name, "sha": tag})
    check_ref(created, name, tag)
    confirm(api, review, env, tag)
    return tag
