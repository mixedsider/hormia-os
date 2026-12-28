"""Read-only PR policy. Never include input values in diagnostics."""
import json
import os
import re
import urllib.request


class Rejected(ValueError):
    pass


def require(ok, reason):
    if not ok:
        raise Rejected(reason)


def path_ok(path):
    return not re.search(r"[\x00-\x1f\x7f\\*?\[\]]", path) and all(
        p not in ("", ".", "..") and p == p.strip() for p in path.split("/"))


CONTROL_LINE = re.compile(
    r"(?:agent|branch|write[-_ ]?scope|depends[-_ ]?on)[ \t]*:|"
    r"(?:close[sd]?|fix(?:es|ed)?|resolve[sd]?)(?:[ \t]*:|[ \t]+[^ \t]*#)", re.I)
FENCE = re.compile(r"^ {0,3}(?P<mark>`{3,}|~{3,})(?P<info>.*)$")
INLINE_CODE = re.compile(r"(?<!`)(`+)(?!`).*?(?<!`)\1(?!`)")
RAW_HTML = re.compile(r"^ {0,3}<(?:/?[a-z][a-z0-9-]*(?=[ \t/>]|$)|!(?!--)|\?)", re.I)


def without_inline_code(text):
    return INLINE_CODE.sub(lambda m: " " * len(m[0]), text)


def metadata_lines(body):
    text = body.replace("\r\n", "\n")
    require("\r" not in text, "metadata line endings")
    fence = None
    comment = False
    for line in text.split("\n"):
        marker = FENCE.match(line)
        if fence:
            if marker and marker["mark"].startswith(fence) and not marker["info"].strip(" \t"):
                fence = None
            continue
        if not comment and marker and (marker["mark"][0] == "~" or "`" not in marker["info"]):
            fence = marker["mark"]
            continue
        touched_comment = comment
        remainder = line
        while True:
            if comment:
                _, end, remainder = remainder.partition("-->")
                if not end:
                    break
                comment = False
            markup = without_inline_code(remainder)
            require(not RAW_HTML.match(markup.lstrip() if touched_comment else markup), "raw HTML block")
            start = markup.find("<!--")
            if start < 0:
                if not touched_comment and CONTROL_LINE.match(line):
                    yield line
                break
            require(touched_comment or not CONTROL_LINE.match(line), "inline metadata comment")
            remainder = remainder[start + len("<!--"):]
            touched_comment = comment = True
    require(not fence and not comment, "unfinished Markdown block")


def parse(body, issue=None):
    require(isinstance(body, str), "metadata")
    lines = list(metadata_lines(body))

    def field(pattern):
        for line in lines:
            match = re.fullmatch(pattern, line)
            if match:
                lines.remove(line)
                return match[1]
        raise Rejected("metadata")

    agent = field(r"Agent: ([A-Za-z0-9][A-Za-z0-9._-]*)")
    if issue is None:
        target = int(field(r"Closes #([1-9][0-9]*)"))
        require(not lines and agent.lower() != "unassigned", "PR metadata")
        return target, agent

    branch = field(r"Branch: ((?:feature|fix|docs|refactor|experiment|release)/"
                   + str(issue) + r"-[a-z0-9]+(?:-[a-z0-9]+)*)")
    scopes = re.split(", ?", field(r"Write-Scope: (.+)"))
    require(all(path_ok(s.removesuffix("/")) for s in scopes)
            and len(set(scopes)) == len(scopes), "scope")
    refs = field(r"Depends-On: (none|#[1-9][0-9]*(?:, ?#[1-9][0-9]*)*)")
    deps = [int(n) for n in re.findall("[0-9]+", refs)]
    require(not lines and issue not in deps and len(set(deps)) == len(deps), "issue metadata")
    return branch, agent, scopes, deps


ACTIVE = {"status:in-progress", "status:review", "status:changes-requested"}


def number(n):
    require(type(n) is int and n > 0, "number")
    return n


def opened(rows):
    result = {}
    for row in rows:
        n = number(row["number"])
        require(row["state"] == "open" and n not in result, "open list")
        result[n] = row
    return result


def covers(scope, path):
    return path.startswith(scope) if scope.endswith("/") else path == scope


def conflicts(left, right):
    a, b = left.removesuffix("/"), right.removesuffix("/")
    # A file and a directory cannot occupy the same tree entry.
    return a == b or a.startswith(b + "/") or b.startswith(a + "/")


def reservations(api, pulls):
    markers = set()
    tasks = {}
    for n, row in opened(api.pages("issues")).items():
        if "pull_request" in row:
            require(isinstance(row["pull_request"], dict) and row["pull_request"].get("url"),
                    "PR marker")
            markers.add(n)
            continue
        labels = row["labels"]
        require(isinstance(labels, list) and all(isinstance(x["name"], str) and x["name"]
                                                 for x in labels), "labels")
        states = [x["name"] for x in labels if x["name"].startswith("status:")]
        require(all(x["name"].lower() not in ACTIVE or x["name"] in ACTIVE for x in labels),
                "status spelling")
        if ACTIVE.intersection(states):
            require(len(states) == 1, "issue status")
            task = parse(row["body"], n)
            require(task[1].lower() != "unassigned", "active issue owner")
            tasks[n] = task
    require(markers == pulls.keys(), "inconsistent PR lists")
    return tasks


def check_files(api, route, count, scopes):
    require(number(count) < 3000, "file limit")
    seen = set()
    for row in api.pages(route + "/files"):
        name, status = row["filename"], row["status"]
        require(name not in seen and status in ("added", "removed", "modified", "renamed"),
                "file metadata")
        seen.add(name)
        require(("previous_filename" in row) == (status == "renamed"), "rename")
        paths = [name] if status != "renamed" else [name, row["previous_filename"]]
        for path in paths:
            require(isinstance(path, str) and path.isprintable() and "\\" not in path
                    and all(p not in ("", ".", "..") for p in path.split("/"))
                    and any(covers(s, path) for s in scopes), "file scope")
    require(len(seen) == count, "file count")


def snapshot(pr):
    return (number(pr["number"]), pr["state"], pr["body"], pr["head"]["ref"],
            pr["head"]["sha"], pr["base"]["ref"], pr["base"]["sha"])


def validate(api, event):
    current = number(event["number"])
    route = f"pulls/{current}"
    pr = api.get(route)
    start = snapshot(pr)
    require(start == snapshot(event["pull_request"]) and start[0] == current
            and start[1] == "open" and start[5] == event["repository"]["default_branch"]
            and isinstance(start[5], str) and start[5]
            and all(re.fullmatch("[a-f0-9]{40}", sha) for sha in (start[4], start[6])),
            "stale PR or wrong base")
    pulls = opened(api.pages("pulls"))
    tasks = reservations(api, pulls)
    require(current in pulls and snapshot(pulls[current]) == start, "PR scan")
    claimed = set()
    for n, candidate in pulls.items():
        target, agent = parse(candidate["body"])
        require(number(api.linked(n)) == target and target in tasks and target not in claimed,
                "closing link")
        claimed.add(target)
        branch, owner, _, _ = tasks[target]
        require(candidate["head"]["ref"] == branch and agent == owner, "assignment")

    primary, _ = parse(pr["body"])
    _, _, scopes, deps = tasks[primary]
    for n, (_, _, other, _) in tasks.items():
        if n != primary:
            require(not any(conflicts(a, b) for a in scopes for b in other),
                    "scope conflict")
    for n in deps:
        dep = api.get(f"issues/{n}")
        require(number(dep["number"]) == n and "pull_request" not in dep
                and dep["state"] == "closed" and dep["state_reason"] == "completed",
                "dependency")
    check_files(api, route, pr["changed_files"], scopes)
    final = api.get(route)
    require(snapshot(final) == start and number(final["changed_files"]) == pr["changed_files"],
            "PR changed")


QUERY = """
query($owner:String!, $name:String!, $number:Int!) {
  repository(owner:$owner, name:$name) {
    pullRequest(number:$number) {
      closingIssuesReferences(first:2) {
        totalCount
        pageInfo { hasNextPage }
        nodes { number repository { nameWithOwner } }
      }
    }
  }
}
"""


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        raise Rejected("redirect")


class GitHub:
    def __init__(self, repo, token):
        require(re.fullmatch(r"[\w.-]+/[\w.-]+", repo) and token, "configuration")
        self.repo, self.token = repo, token
        self.opener = urllib.request.build_opener(NoRedirect)

    def request(self, path, data=None):
        request = urllib.request.Request(
            "https://api.github.com/" + path,
            data=json.dumps(data).encode() if data else None,
            headers={"Authorization": "Bearer " + self.token, "Content-Type": "application/json"})
        with self.opener.open(request, timeout=20) as response:
            require(response.status == 200, "API status")
            return json.load(response), response.headers.get("Link", "")

    def get(self, route):
        return self.request(f"repos/{self.repo}/{route}")[0]

    def pages(self, route):
        page = 1
        expected = False
        while True:
            rows, link = self.request(f"repos/{self.repo}/{route}?per_page=100&page={page}")
            require(isinstance(rows, list) and len(rows) <= 100, "REST page")
            require(rows or not expected, "missing REST page")
            expected = bool(re.search(r'\brel\s*=\s*"?next\b', link, re.I))
            yield from rows
            if len(rows) < 100:
                require(not expected, "short page")
                return
            page += 1

    def linked(self, n):
        owner, name = self.repo.split("/")
        result, _ = self.request("graphql", dict(query=QUERY, variables=dict(
            owner=owner, name=name, number=n)))
        require("errors" not in result, "GraphQL error")
        refs = result["data"]["repository"]["pullRequest"]["closingIssuesReferences"]
        nodes = refs["nodes"]
        require(number(refs["totalCount"]) == 1 and refs["pageInfo"]["hasNextPage"] is False
                and isinstance(nodes, list) and len(nodes) == 1
                and nodes[0]["repository"]["nameWithOwner"] == self.repo, "closing references")
        return number(nodes[0]["number"])


def run(stream, repo, token):
    try:
        validate(GitHub(repo, token), json.load(stream))
    except Rejected as error:
        print("Agent policy rejected:", error)
    except Exception:
        print("Agent policy failed to read or validate GitHub data.")
    else:
        print("Agent policy passed: linked issue, reservations and changed files.")
        return 0
    return 1


if __name__ == "__main__":
    with open(os.environ["GITHUB_EVENT_PATH"], encoding="utf-8") as event_file:
        raise SystemExit(run(event_file, os.environ["GITHUB_REPOSITORY"], os.environ["GH_TOKEN"]))
