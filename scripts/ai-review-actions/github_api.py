"""A bounded, single-origin REST client. No retries, redirects or remote diagnostics."""

import http.client
import re

from review_protocol import encode, strict_json

REPO = "mixedsider/hormia-os"
REPO_ID = 1514833805
MAX_RESPONSE = 8 * 1024 * 1024


def require(condition):
    if not condition:
        raise ValueError


def number(value, minimum=1):
    require(type(value) is int and minimum <= value <= 2**63 - 1)
    return value


def sha(value):
    require(re.fullmatch("[0-9a-f]{40}", value) and value != "0" * 40)
    return value


class GitHub:
    def __init__(self, token):
        require(token)
        self.token = token

    def request(self, path, data=None, expected=200, *, method=None):
        connection = http.client.HTTPSConnection("api.github.com", timeout=12)
        try:
            connection.request(
                method or ("GET" if data is None else "POST"),
                f"/repos/{REPO}" + ("/" + path if path else ""),
                body=None if data is None else encode(data),
                headers={"Authorization": "Bearer " + self.token, "User-Agent": "hormia-ai-review",
                         "Accept": "application/vnd.github+json", "Content-Type": "application/json",
                         "X-GitHub-Api-Version": "2022-11-28"})
            res = connection.getresponse()
            require(res.status == expected and
                    res.getheader("Content-Type", "").split(";")[0].lower() == "application/json" and
                    res.getheader("Content-Encoding", "identity") == "identity")
            size = res.getheader("Content-Length")
            transfer = res.getheader("Transfer-Encoding")
            if size is None:
                require(transfer and transfer.lower() == "chunked")
            else:
                require(transfer is None and re.fullmatch("[0-9]{1,10}", size)
                        and int(size) <= MAX_RESPONSE)
            raw = res.read(MAX_RESPONSE + 1)
            require(len(raw) <= MAX_RESPONSE and (size is None or len(raw) == int(size)))
            return strict_json(raw), res.getheader("Link", "")
        finally:
            connection.close()

    def get(self, path):
        obj, link = self.request(path)
        require(not link)
        return obj

    def post(self, path, data, expected=201):
        obj, link = self.request(path, data, expected)
        require(not link)
        return obj

    def update_comment(self, comment_id, body):
        obj, link = self.request(f"issues/comments/{number(comment_id)}", {"body": body}, method="PATCH")
        require(not link)
        return obj

    def pages(self, path):
        # Always construct the next URL locally, including for an exactly full final page.
        more = False
        for page in range(1, 11):
            rows, link = self.request(f"{path}?per_page=100&page={page}")
            require(isinstance(rows, list) and len(rows) <= 100 and (rows or not more))
            more = bool(re.search(r'\brel\s*=\s*"?next\b', link, re.I))
            if len(rows) < 100:
                require(not more)
                yield from rows
                return
            yield from rows
        raise ValueError
