#!/usr/bin/env python3
"""core/packaging/THIRD-PARTY-NOTICES.txt: the other open-source projects Plutos OS ships, with
their licence texts (MIT, BSD and Apache-2.0 ask that the notices travel with
every copy). Every package installs the file in /usr/share/doc/<package>/.

Only what ships counts: the crates the workspaces' programs link (normal
dependencies of workspace members, for Linux; not dev-dependencies, not
build scripts or proc-macros) and the npm packages the UI bundles (the
production dependencies in package-lock.json, not optional native add-ons),
the few files vendored into the tree ([`VENDORED`], with the licence file
beside them), and the data a package build fetches at a pinned version
([`FETCHED`]: EasyPrivacy, Plutos Browser's tracker list).
Libraries the programs load from Ubuntu (GTK, WebKitGTK, ...) carry their own
copyright files in their own packages.

Three steps, because the crate sources and node_modules live in different
build images:
  tools/third-party-notices.py cargo core/Cargo.toml desktop/Cargo.toml os/Cargo.toml --out crates.json
      (in desktop/docker/rig-run.sh: needs cargo and the registry's sources)
  tools/third-party-notices.py npm desktop/ui --out npm.json
      (in desktop/docker/ui-run.sh: needs node_modules)
  tools/third-party-notices.py write crates.json npm.json --out core/packaging/THIRD-PARTY-NOTICES.txt
tools/third-party-notices.sh runs all three.
"""

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys

TARGET = "x86_64-unknown-linux-gnu"
LICENSE_NAME = re.compile(r"^(licen[cs]e|copying|notice|copyright|unlicense)([-._].*)?$", re.I)
MAX_TEXT = 64 * 1024
# What cargo() and npm() write for a project whose manifest names no licence.
NO_LICENSE = "see its licence file"


APACHE_REF = (
    "Apache License, Version 2.0. The full text is in /usr/share/common-licenses/Apache-2.0 "
    "on Ubuntu, and at https://www.apache.org/licenses/LICENSE-2.0."
)


# Code copied into the tree, pinned to a release, that no lock file lists:
# (folder with its licence file, name, version, licence, upstream).
VENDORED = [
    ("desktop/apps/browser/data/readability", "@mozilla/readability", "0.6.0", "Apache-2.0",
     "https://github.com/mozilla/readability"),
]


# Data fetched when a package is built, pinned to one version by its sha256:
# (folder with its licence file and its `pin`, whose VERSION= line names the
# version, name, licence, upstream).
FETCHED = [
    ("desktop/apps/browser/data/easyprivacy", "EasyPrivacy", "GPL-3.0-or-later OR CC-BY-SA-3.0+",
     "https://easylist.to/"),
]


def pinned_version(folder):
    with open(os.path.join(folder, "pin")) as f:
        for line in f:
            if line.startswith("VERSION="):
                return line.split("=", 1)[1].strip()
    raise SystemExit(f"{folder}/pin has no VERSION= line")


def vendored():
    root = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
    out = {}
    for folder, name, licence, url in FETCHED:
        path = os.path.join(root, folder)
        version = pinned_version(path)
        out[f"{name} {version}"] = {
            "name": name,
            "version": version,
            "license": licence,
            "url": url,
            "texts": license_texts(path),
        }
    for folder, name, version, licence, url in VENDORED:
        out[f"{name} {version}"] = {
            "name": name,
            "version": version,
            "license": licence,
            "url": url,
            "texts": license_texts(os.path.join(root, folder)),
        }
    return out


def shorten(text):
    """The Apache-2.0 licence text itself, which Ubuntu ships once in
    /usr/share/common-licenses, becomes a pointer to it (Debian's practice);
    every other text (MIT and BSD notices, NOTICE files) stays whole."""
    flat = " ".join(text.split())
    if "Apache License" in flat[:200] and "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION" in flat:
        return APACHE_REF
    return text


def license_texts(directory, extra=None):
    """The licence files in a package's own folder, by name, as text."""
    names = []
    try:
        names = sorted(n for n in os.listdir(directory) if LICENSE_NAME.match(n))
    except OSError:
        pass
    if extra and extra not in names:
        names.append(extra)
    texts = []
    for n in names:
        path = os.path.join(directory, n)
        if not os.path.isfile(path):
            continue
        with open(path, "rb") as f:
            raw = f.read(MAX_TEXT)
        texts.append(shorten(raw.decode("utf-8", "replace").replace("\r\n", "\n").strip()))
    # A crate with both LICENSE-APACHE and LICENSE-MIT keeps one pointer.
    return list(dict.fromkeys(texts))


def cargo(manifests):
    out = {}
    for manifest in manifests:
        meta = json.loads(
            subprocess.check_output(
                ["cargo", "metadata", "--format-version", "1", "--locked",
                 "--filter-platform", TARGET, "--manifest-path", manifest],
                text=True,
            )
        )
        pkgs = {p["id"]: p for p in meta["packages"]}
        nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
        members = set(meta["workspace_members"])
        # Normal dependencies only, from the members outwards; proc-macros
        # run at build time and are not in the programs.
        seen, todo = set(), list(members)
        while todo:
            pid = todo.pop()
            if pid in seen:
                continue
            seen.add(pid)
            for d in nodes[pid]["deps"]:
                if not any(k["kind"] is None for k in d["dep_kinds"]):
                    continue
                dep = pkgs[d["pkg"]]
                if any("proc-macro" in t["kind"] for t in dep["targets"]):
                    continue
                todo.append(d["pkg"])
        for pid in seen - members:
            p = pkgs[pid]
            if p.get("source") is None:
                continue  # a path dependency: this repository's own code
            key = f'{p["name"]} {p["version"]}'
            folder = os.path.dirname(p["manifest_path"])
            out[key] = {
                "name": p["name"],
                "version": p["version"],
                "license": p.get("license") or NO_LICENSE,
                "url": p.get("repository") or p.get("homepage") or "",
                "texts": license_texts(folder, p.get("license_file")),
            }
    return out


def npm(ui):
    with open(os.path.join(ui, "package-lock.json")) as f:
        lock = json.load(f)
    out = {}
    for path, p in lock["packages"].items():
        if not path or p.get("dev") or p.get("optional") or p.get("devOptional"):
            continue
        folder = os.path.join(ui, path)
        name = path.split("node_modules/")[-1]
        version = p.get("version", "")
        url = ""
        try:
            with open(os.path.join(folder, "package.json")) as f:
                pj = json.load(f)
            repo = pj.get("repository")
            url = repo.get("url", "") if isinstance(repo, dict) else (repo or "")
        except OSError:
            pass
        out[f"{name} {version}"] = {
            "name": name,
            "version": version,
            "license": p.get("license") or NO_LICENSE,
            "url": url,
            "texts": license_texts(folder),
        }
    return out


def write(fragments, out_path):
    entries = vendored()
    for frag in fragments:
        with open(frag) as f:
            entries.update(json.load(f))
    # A project with neither a licence nor a licence text would get the line
    # "Licensed under see its licence file", which tells the reader nothing.
    unknown = sorted(f"{e['name']} {e['version']}" for e in entries.values()
                     if not e["texts"] and (e.get("license") or NO_LICENSE) == NO_LICENSE)
    if unknown:
        raise SystemExit(
            "third-party-notices: no licence and no licence file for " + ", ".join(unknown)
            + ": what can't be named can't be shipped. Find the licence in the project's source,"
            + " or replace the dependency."
        )
    # One copy of each distinct licence text, with every project it covers.
    groups = {}
    for key in sorted(entries, key=str.lower):
        e = entries[key]
        texts = list(dict.fromkeys(shorten(t) for t in e["texts"])) or [
            f"Licensed under {e['license']}. The full text is at https://spdx.org/licenses/ "
            "(and, on Ubuntu, in /usr/share/common-licenses/)."
        ]
        body = "\n\n".join(texts)
        h = hashlib.sha256(" ".join(body.split()).encode()).hexdigest()
        groups.setdefault(h, {"body": body, "who": []})["who"].append(e)
    lines = [
        "Plutos OS: third-party notices",
        "=============================",
        "",
        "Plutos OS is licensed under Apache-2.0 (see LICENSE). It includes the open-source",
        "projects below, each under its own licence, reproduced here as their authors ask.",
        "Generated by tools/third-party-notices.py; do not edit by hand.",
        "",
        f"{len(entries)} projects.",
        "",
    ]
    for g in sorted(groups.values(), key=lambda g: (g["who"][0]["name"].lower(), g["who"][0]["version"])):
        lines.append("-" * 78)
        for e in g["who"]:
            url = f" <{e['url']}>" if e["url"] else ""
            lines.append(f"{e['name']} {e['version']} ({e['license']}){url}")
        lines.append("")
        lines.append(g["body"])
        lines.append("")
    with open(out_path, "w") as f:
        f.write("\n".join(lines).rstrip() + "\n")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("step", choices=["cargo", "npm", "write"])
    ap.add_argument("inputs", nargs="+")
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    if a.step == "write":
        write(a.inputs, a.out)
        return
    data = cargo(a.inputs) if a.step == "cargo" else npm(a.inputs[0])
    with open(a.out, "w") as f:
        json.dump(data, f, sort_keys=True)
    print(f"{a.step}: {len(data)} projects", file=sys.stderr)


if __name__ == "__main__":
    main()
