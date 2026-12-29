#!/usr/bin/env python3
"""Checks Pakyard's app lists: the shape of every entry, and (with --online) that every
release repository, Homebrew cask or formula, winget id, Flathub id, Snap, npm, PyPI and
crates.io package actually exists. Run it before sending a pull request:

    python3 catalog/check.py            # shape only, no network
    python3 catalog/check.py --online   # also look every source up
"""

import json
import os
import re
import socket
import sys
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor

ROOT = os.path.dirname(os.path.abspath(__file__))
OSES = {"macos", "windows", "linux", "android"}
# Keys a source can have: Pakyard's package managers, and the places that aren't one.
MANAGERS = {"brew", "formula", "mas", "winget", "choco", "scoop", "msstore", "apt", "dnf", "zypper", "pacman",
            "flatpak", "snap", "npm", "pnpm", "yarn", "pip", "pipx", "uv", "cargo", "gem"}
OTHER = {"release", "appstore", "play", "chrome", "web"}
ID = re.compile(r"^[a-z0-9][a-z0-9.-]{0,63}$")


# IPv4 first: urllib tries addresses in turn, so on a network where IPv6 goes nowhere every
# lookup would wait out its timeout.
_addresses = socket.getaddrinfo
socket.getaddrinfo = lambda *a, **k: sorted(_addresses(*a, **k), key=lambda x: x[0] != socket.AF_INET)


def fail(errors, where, msg):
    errors.append(f"{where}: {msg}")


def source_value(v):
    """A source is "id" or {"id": "...", "platforms": [...]}."""
    if isinstance(v, str):
        return v, None
    if isinstance(v, dict) and isinstance(v.get("id"), str):
        return v["id"], v.get("platforms")
    return None, None


def check_shape():
    errors, apps = [], []
    index = json.load(open(os.path.join(ROOT, "index.json")))
    if index.get("schema") != 1:
        fail(errors, "index.json", "schema must be 1")
    seen_lists = set()
    for entry in index.get("lists", []):
        lid, file = entry.get("id"), entry.get("file", "")
        where = f"index.json → {lid}"
        if not isinstance(lid, str) or not ID.match(lid) or lid in seen_lists:
            fail(errors, where, "list ids are unique, lower-case letters, digits and -")
        seen_lists.add(lid)
        path = os.path.normpath(os.path.join(ROOT, file))
        if not path.startswith(ROOT) or not os.path.isfile(path):
            fail(errors, where, f"no file {file}")
            continue
        lst = json.load(open(path))
        if lst.get("id") != lid:
            fail(errors, file, f"id should be {lid}")
        for k in ("name", "description"):
            if not isinstance(lst.get(k), str) or not lst[k].strip():
                fail(errors, file, f"needs a {k}")
        seen = set()
        for a in lst.get("apps", []):
            w = f"{file} → {a.get('id')}"
            if not isinstance(a.get("id"), str) or not ID.match(a["id"]) or a["id"] in seen:
                fail(errors, w, "app ids are unique in a list, lower-case letters, digits, . and -")
            seen.add(a.get("id"))
            for k in ("name", "description"):
                if not isinstance(a.get(k), str) or not a[k].strip():
                    fail(errors, w, f"needs a {k}")
            if len(a.get("description", "")) > 160:
                fail(errors, w, "keep the description under 160 characters")
            if "launcher" in a and not isinstance(a["launcher"], bool):
                fail(errors, w, "launcher is true or false")
            if "minMacos" in a and not (isinstance(a["minMacos"], str) and re.match(r"^\d+(\.\d+){0,2}$", a["minMacos"])):
                fail(errors, w, 'minMacos is a version, like "27" or "14.4"')
            for k in ("homepage", "icon"):
                if k in a and not str(a[k]).startswith("https://"):
                    fail(errors, w, f"{k} must be an https:// link")
            if "platforms" in a and (not isinstance(a["platforms"], list) or not set(a["platforms"]) <= OSES):
                fail(errors, w, f"platforms are some of {sorted(OSES)}")
            src = a.get("sources")
            if not isinstance(src, dict) or not src:
                fail(errors, w, "needs at least one source")
                continue
            for k, v in src.items():
                val, plats = source_value(v)
                if k not in MANAGERS | OTHER:
                    fail(errors, w, f"unknown source {k}")
                elif not val:
                    fail(errors, w, f"source {k} needs an id")
                elif plats is not None and (not isinstance(plats, list) or not set(plats) <= OSES):
                    fail(errors, w, f"{k} platforms are some of {sorted(OSES)}")
                elif k in ("appstore", "web") and not val.startswith("https://"):
                    fail(errors, w, f"{k} must be an https:// link")
                elif k == "release" and not re.match(r"^[\w.-]+/[\w.-]+$", val):
                    fail(errors, w, "release is owner/repo on GitHub")
                apps.append((w, k, val))
    return errors, apps


def get(url, method="GET"):
    req = urllib.request.Request(url, method=method, headers={"User-Agent": "pakyard-catalog-check"})
    tok = os.environ.get("GITHUB_TOKEN")
    if tok and url.startswith("https://api.github.com/"):
        req.add_header("Authorization", f"Bearer {tok}")
    try:
        with urllib.request.urlopen(req, timeout=20) as r:
            return r.status, r.read()
    except urllib.error.HTTPError as e:
        return e.code, b""
    except Exception:
        return 0, b""


def lookup(kind, val):
    """True / False, or None when there's no way to check from here."""
    if kind == "release":
        s, body = get(f"https://api.github.com/repos/{val}/releases/latest")
        return s == 200
    if kind in ("brew", "formula"):
        if "/" in val:  # a tap's cask: look in the tap's repository
            user, tap, name = val.split("/")
            folder = "Casks" if kind == "brew" else "Formula"
            s, _ = get(f"https://api.github.com/repos/{user}/homebrew-{tap}/contents/{folder}/{name}.rb")
            return s == 200
        s, _ = get(f"https://formulae.brew.sh/api/{'cask' if kind == 'brew' else 'formula'}/{val}.json")
        return s == 200
    if kind == "winget":
        parts = val.split(".")
        path = "/".join([val[0].lower()] + parts)
        s, _ = get(f"https://api.github.com/repos/microsoft/winget-pkgs/contents/manifests/{path}")
        return s == 200
    if kind == "flatpak":
        s, _ = get(f"https://flathub.org/api/v2/appstream/{val}")
        return s == 200
    if kind == "snap":
        s, _ = get(f"https://snapcraft.io/{val}", "HEAD")
        return s == 200
    if kind in ("npm", "pnpm", "yarn"):
        s, _ = get(f"https://registry.npmjs.org/{val}", "HEAD")
        return s == 200
    if kind in ("pip", "pipx", "uv"):
        s, _ = get(f"https://pypi.org/pypi/{val}/json", "HEAD")
        return s == 200
    if kind == "cargo":
        s, _ = get(f"https://crates.io/api/v1/crates/{val}")
        return s == 200
    if kind == "gem":
        s, _ = get(f"https://rubygems.org/api/v1/gems/{val}.json")
        return s == 200
    if kind == "play":
        s, _ = get(f"https://play.google.com/store/apps/details?id={val}", "HEAD")
        return s == 200
    if kind == "chrome":
        s, _ = get(f"https://chromewebstore.google.com/detail/{val}", "HEAD")
        return s == 200
    if kind in ("appstore", "web"):
        s, _ = get(val, "HEAD")
        return s in (200, 301, 302, 307, 308, 403, 405)
    return None


def main():
    errors, apps = check_shape()
    if "--online" in sys.argv:
        with ThreadPoolExecutor(8) as pool:
            results = list(pool.map(lambda x: (x, lookup(x[1], x[2])), apps))
        for (w, k, v), ok in results:
            if ok is False:
                fail(errors, w, f"{k} {v} wasn't found")
    for e in errors:
        print("✗", e)
    print(f"{len(apps)} sources checked, {len(errors)} problem{'s' if len(errors) != 1 else ''}")
    sys.exit(1 if errors else 0)


if __name__ == "__main__":
    main()
