"""Small release API clients. Never send API credentials to redirects or upload tickets."""
import base64
import http.client
import json
import os
import re
from urllib.parse import urlsplit


def require(ok, message):
    if not ok:
        raise ValueError(message)


def plain(value):
    return isinstance(value, str) and re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9_.-]{0,127}", value) and ".." not in value


def release_title(tag):
    return tag[1:] if re.fullmatch(r"v[0-9]+[.][0-9]+[.][0-9]+", tag) else tag


def asset_name(value):
    return isinstance(value, str) and re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9_.-]{0,159}", value)


def repo_name(repo):
    parts = repo.split("/")
    require(len(parts) == 2 and all(map(plain, parts)), "expected owner/repository")
    return repo


def request(host, method, path, headers, body=None, *, missing=False, upload=False):
    conn = http.client.HTTPSConnection(host, timeout=120 if upload else 30)
    try:
        conn.request(method, path, body=body, headers={"User-Agent": "Lunet-Release/1", **headers})
        with conn.getresponse() as response:
            if missing and response.status == 404:
                return None
            require(response.status in (200, 201, 204), f"{method} on {host} returned HTTP {response.status}")
            if upload:
                return
            raw = response.read(2 * 1024 * 1024 + 1)
            require(len(raw) <= 2 * 1024 * 1024, "oversized API response")
            return json.loads(raw) if raw else {}
    finally:
        conn.close()


def ticket_upload(ticket, file):
    target = urlsplit(ticket["url"])
    host = target.hostname
    require(target.scheme == "https" and host and target.port in (None, 443) and not target.fragment
            and target.username is None and host.endswith((".myhuaweicloud.com", ".gitcode.com", ".atomgit.com")),
            "unexpected upload ticket origin")
    headers = ticket["headers"]
    require(isinstance(headers, dict) and headers and len({k.lower() for k in headers}) == len(headers),
            "malformed upload ticket headers")
    for key, value in headers.items():
        require(re.fullmatch(r"[a-zA-Z0-9_-]+", key) and key.lower() not in
                {"authorization", "cookie", "private-token", "proxy-authorization", "transfer-encoding",
                 "host", "content-length", "connection"} and isinstance(value, str) and
                all(32 <= ord(ch) <= 126 for ch in value), "unexpected upload ticket header")
    path = target.path + ("?" + target.query if target.query else "")
    with file.open("rb") as stream:
        request(host, "PUT", path, {**headers, "Content-Length": str(os.fstat(stream.fileno()).st_size)},
                stream, upload=True)


class Platform:
    def __init__(self, github, repo, branch):
        self.github = github
        self.repo = repo_name(repo)
        require(plain(branch), "invalid default branch")
        self.branch = branch
        self.host = "api.github.com" if github else "api.gitcode.com"
        self.root = ("" if github else "/api/v5") + f"/repos/{repo}"
        name = "LUNET_GITHUB_TOKEN" if github else "LUNET_GITCODE_TOKEN"
        self.token = os.getenv(name)
        require(self.token and self.token.isascii() and self.token.isprintable(), f"missing or invalid {name}")

    def api(self, method, path, data=None, missing=False):
        headers = {"Authorization": "Bearer " + self.token, "Accept": "application/json"}
        if data is not None:
            headers["Content-Type"] = "application/json"
        return request(self.host, method, self.root + path, headers,
                       None if data is None else json.dumps(data).encode(), missing=missing)

    def check_target(self):
        repo = self.api("GET", "")
        require(repo.get("default_branch") == self.branch and repo.get("private") is False,
                "expected an existing public repository with the reviewed default branch")

    def release(self, tag, marker):
        result = self.api("GET", "/releases/tags/" + tag, missing=True)
        if result is None:
            body = {"tag_name": tag, "target_commitish": self.branch, "name": release_title(tag), "body": marker}
            body.update({"prerelease": True, "make_latest": "false"} if self.github else {"release_status": "pre"})
            result = self.api("POST", "/releases", body)
        require(result.get("tag_name") == tag and result.get("body") == marker, "existing release has another identity")
        if self.github:
            require(type(result.get("id")) is int and result["id"] > 0 and not result.get("draft"), "invalid release")
        return result

    def upload(self, release, path):
        tag = release["tag_name"]
        require(asset_name(path.name) and path.is_file() and not path.is_symlink(), "invalid asset")
        if any(item.get("name") == path.name for item in release.get("assets", [])):
            return  # always re-read and verify below, never overwrite
        require(release.get("prerelease") if self.github else release.get("release_status") == "pre",
                "refusing to add files to a promoted release")
        if self.github:
            route = self.root + "/releases/" + str(release["id"]) + "/assets?name=" + path.name
            with path.open("rb") as stream:
                headers = {"Authorization": "Bearer " + self.token, "Content-Type": "application/octet-stream",
                           "Content-Length": str(os.fstat(stream.fileno()).st_size)}
                request("uploads.github.com", "POST", route, headers, stream, upload=True)
        else:
            ticket_upload(self.api("GET", f"/releases/{tag}/upload_url?file_name={path.name}"), path)

    def promote(self, release, marker):
        tag = release["tag_name"]
        if self.github and release.get("prerelease"):
            self.api("PATCH", "/releases/" + str(release["id"]), {"prerelease": False, "make_latest": "true"})
        if not self.github and release.get("release_status") == "pre":
            self.api("PATCH", "/releases/" + tag, {"name": release_title(tag), "body": marker, "release_status": "latest"})

    def read_feed(self, name):
        path = "updates/" + name
        entry = self.api("GET", "/contents/" + path + "?ref=" + self.branch, missing=True)
        if entry is None:
            return None, None
        require(entry.get("type") == "file" and entry.get("path") == path and entry.get("encoding") == "base64"
                and re.fullmatch(r"[a-f0-9]{40,64}", entry.get("sha", "")), "unexpected update pointer")
        content = base64.b64decode("".join(entry["content"].split()), validate=True)
        require(0 < len(content) <= 65536, "invalid update pointer length")
        return entry["sha"], content

    def set_feed(self, name, data, previous):
        body = {"branch": self.branch, "content": base64.b64encode(data).decode(), "message": "Update " + name}
        if previous:
            body["sha"] = previous
        self.api("PUT" if previous or self.github else "POST", "/contents/updates/" + name, body)
        require(self.read_feed(name)[1] == data, "repository pointer read-back failed")
