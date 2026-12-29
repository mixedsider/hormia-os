"""Small GitHub.com REST client. Never follow a response URL with credentials."""
from contextlib import closing
import http.client
import json
import re
from urllib.parse import urlsplit

from report import MAX_ZIP, decode, number, require

REPO = "mixedsider/hormia-os"
API_HOST = "api.github.com"
API_LIMIT = 8 * 1024 * 1024
PAGE_SIZE = 100
MAX_PAGES = 5


def read(response, limit):
    size = response.getheader("Content-Length")
    if size is not None:
        require(size.isdecimal() and int(size) <= limit)
    raw = response.read(limit + 1)
    require(len(raw) <= limit and (size is None or len(raw) == int(size)))
    return raw


def storage(location):
    url = urlsplit(location)
    require(url.scheme == "https" and not url.fragment and url.path.startswith("/"))
    require(re.fullmatch(r"[a-z0-9-]+\.(blob\.core\.windows\.net|actions\.githubusercontent\.com)",
                         url.netloc))
    with closing(http.client.HTTPSConnection(url.netloc, timeout=15)) as conn:
        conn.request("GET", url.path + ("?" + url.query if url.query else ""), headers={})
        response = conn.getresponse()
        require(response.status == 200)
        return read(response, MAX_ZIP)


class Rest:
    def __init__(self, token):
        require(token)
        self.headers = {
            "Accept": "application/vnd.github+json",
            "Authorization": "Bearer " + token,
            "Content-Type": "application/json",
            "User-Agent": "hormia-ci-report",
            "X-GitHub-Api-Version": "2022-11-28",
        }

    def request(self, path, method="GET", body=None, *, download=False):
        with closing(http.client.HTTPSConnection(API_HOST, timeout=15)) as conn:
            conn.request(method, f"/repos/{REPO}{path}", body=body, headers=self.headers)
            response = conn.getresponse()
            if download and response.status == 302:
                return storage(response.getheader("Location"))
            require(response.status == (201 if method == "POST" else 200))
            if download:
                return read(response, MAX_ZIP)
            return decode(read(response, API_LIMIT)), 'rel="next"' in response.getheader("Link", "")

    def get(self, path):
        data, more = self.request(path)
        require(type(data) is dict and not more)
        return data

    def items(self, path, key=None):
        rows, seen = [], set()
        total = None
        separator = "&" if "?" in path else "?"
        for page in range(1, MAX_PAGES + 1):
            url = f"{path}{separator}per_page={PAGE_SIZE}&page={page}"
            data, more = self.request(url)
            if key:
                count = data["total_count"]
                require(type(count) is int and 0 <= count <= PAGE_SIZE * MAX_PAGES)
                require(total is None or count == total)
                total = count
                data = data[key]
            require(type(data) is list and len(data) <= PAGE_SIZE)
            for row in data:
                ident = number(row["id"])
                require(ident not in seen)
                seen.add(ident)
                rows.append(row)
            if not more:
                require(total is None or len(rows) == total)
                return rows
            require(len(data) == PAGE_SIZE)
        raise ValueError("Incomplete REST collection")

    def download(self, ident):
        return self.request(f"/actions/artifacts/{number(ident)}/zip", download=True)

    def write(self, method, path, body):
        require((method == "POST" and re.fullmatch(r"/issues/[1-9][0-9]*/comments", path))
                or (method == "PATCH" and re.fullmatch(r"/issues/comments/[1-9][0-9]*", path)))
        data, more = self.request(path, method, json.dumps({"body": body}).encode())
        require(type(data) is dict and not more)
        return data
