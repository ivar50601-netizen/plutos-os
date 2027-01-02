#!/usr/bin/env python3
"""Check the relative links in Plutos's own Markdown: README.md, CONTRIBUTING.md,
the examples and the READMEs under core/.

A link must point to a file or folder that git tracks, inside the repository.
A link to a heading (`#install`, `guide.md#start`) must match a heading of
that page, made into an anchor the way GitHub makes it. Web and mail links
are left alone, and so is anything in code.

Usage: python3 tools/check-links.py [--root DIR] [FILE...]
With no FILE, it checks the set above. Exits 1 if a link is broken.
Standard library only.
"""

import argparse
import os
import re
import subprocess
import sys
import unicodedata
from pathlib import Path, PurePosixPath
from urllib.parse import unquote

# A scheme (https:, mailto:, ...) or a link to another host.
EXTERNAL = re.compile(r"^(?:[a-zA-Z][a-zA-Z0-9+.-]*:|//)")
FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})")
ATX = re.compile(r"^ {0,3}(#{1,6})(?:[ \t]+(.*?))?(?:[ \t]+#+)?[ \t]*$")
SETEXT = re.compile(r"^ {0,3}(=+|-+)[ \t]*$")
REF_DEF = re.compile(r"^ {0,3}\[[^\]]+\]:[ \t]*(<[^>]*>|\S+)")
HTML_ID = re.compile(r"""<[a-zA-Z][^>]*?\s(?:id|name)\s*=\s*["']([^"']+)["']""")
CODE_SPAN = re.compile(r"(`+)(.+?)\1")


def tracked(root):
    """Every file git tracks, and every folder that holds one."""
    out = subprocess.run(
        ["git", "-C", str(root), "ls-files", "-z"], check=True, capture_output=True
    ).stdout
    files = {name for name in os.fsdecode(out).split("\0") if name}
    folders = {""}
    for name in files:
        for parent in PurePosixPath(name).parents:
            folders.add(str(parent) if str(parent) != "." else "")
    return files, folders


def default_files(root):
    files, _ = tracked(root)
    chosen = []
    for name in files:
        parts = PurePosixPath(name).parts
        if name in ("README.md", "CONTRIBUTING.md"):
            chosen.append(name)
        elif parts[0] == "examples" and name.endswith(".md"):
            chosen.append(name)
        elif parts[0] == "core" and parts[-1] == "README.md" and "tests" not in parts:
            chosen.append(name)
    return sorted(chosen)


def prose_lines(text):
    """(line number, line) for each line outside fenced and indented code."""
    fence = None
    previous_blank = True
    for number, line in enumerate(text.splitlines(), 1):
        match = FENCE.match(line)
        if fence:
            if match and match.group(1)[0] == fence[0] and len(match.group(1)) >= len(fence):
                fence = None
            previous_blank = False
            continue
        if match:
            fence = match.group(1)
            continue
        if previous_blank and (line.startswith("    ") or line.startswith("\t")) and line.strip():
            continue  # indented code; stays blank-preceded for the next code line
        previous_blank = not line.strip()
        yield number, line


def without_code_spans(line):
    return CODE_SPAN.sub(lambda m: " " * len(m.group(0)), line)


def inline_targets(line):
    """The destinations of [text](dest) and ![alt](dest) in one line."""
    i = 0
    while True:
        i = line.find("](", i)
        if i < 0:
            return
        j = i + 2
        while j < len(line) and line[j] in " \t":
            j += 1
        if j < len(line) and line[j] == "<":
            end = line.find(">", j)
            if end < 0:
                return
            yield line[j + 1 : end]
            i = end
            continue
        depth, k = 0, j
        while k < len(line):
            c = line[k]
            if c == "\\":
                k += 2
                continue
            if c == "(":
                depth += 1
            elif c == ")":
                if depth == 0:
                    break
                depth -= 1
            elif c in " \t" and depth == 0:
                break  # a title follows
            k += 1
        if k > j:
            yield line[j:k]
        i = k


def targets(text):
    for number, line in prose_lines(text):
        line = without_code_spans(line)
        match = REF_DEF.match(line)
        if match:
            dest = match.group(1)
            yield number, dest[1:-1] if dest.startswith("<") else dest
            continue
        for dest in inline_targets(line):
            yield number, dest


def heading_text(raw):
    """The text GitHub shows for a heading's Markdown."""
    text = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", raw)  # links and pictures
    text = re.sub(r"!?\[([^\]]*)\]\[[^\]]*\]", r"\1", text)
    text = re.sub(r"<[^>]+>", "", text)  # HTML tags
    text = re.sub(r"(`+)(.+?)\1", r"\2", text)
    text = re.sub(r"(\*\*|\*)(?=\S)(.+?)(?<=\S)\1", r"\2", text)
    # _ and __ mark emphasis only at a word's edge: snake_case_name keeps them.
    text = re.sub(r"(?<!\w)(__|_)(?=\S)(.+?)(?<=\S)\1(?!\w)", r"\2", text)
    text = re.sub(r"~~(.+?)~~", r"\1", text)
    return text


def slug(raw):
    """GitHub's anchor for a heading: lower case, letters, digits, - and _ kept, spaces to -."""
    text = heading_text(raw).strip().lower()
    kept = []
    for c in text:
        cat = unicodedata.category(c)
        if c in "-_" or c == " " or cat[0] in "LN" or cat == "Mn":
            kept.append(c)
    return "".join(kept).replace(" ", "-")


def anchors(text):
    seen = {}
    found = set()
    lines = list(prose_lines(text))
    for index, (number, line) in enumerate(lines):
        for match in HTML_ID.finditer(line):
            found.add(match.group(1))
        heading = None
        match = ATX.match(line)
        if match:
            heading = match.group(2) or ""
        elif index + 1 < len(lines):
            next_number, next_line = lines[index + 1]
            if (
                next_number == number + 1
                and line.strip()
                and SETEXT.match(next_line)
                and not ATX.match(line)
                and not line.startswith((" " * 4, "\t", ">", "-", "*", "+"))
            ):
                heading = line.strip()
        if heading is None:
            continue
        base = slug(heading)
        count = seen.get(base, 0)
        seen[base] = count + 1
        found.add(base if count == 0 else f"{base}-{count}")
    return found


def check(root, files):
    """Problems, one line each: `file:line: what is wrong`."""
    root = Path(root)
    tracked_files, tracked_folders = tracked(root)
    cache = {}

    def page_anchors(name):
        if name not in cache:
            cache[name] = anchors((root / name).read_text(encoding="utf-8"))
        return cache[name]

    problems = []
    for name in files:
        text = (root / name).read_text(encoding="utf-8")
        here = PurePosixPath(name).parent
        for number, dest in targets(text):
            if not dest or EXTERNAL.match(dest):
                continue
            path, _, anchor = dest.partition("#")
            path = unquote(path.split("?", 1)[0])
            if path:
                joined = PurePosixPath(path.lstrip("/")) if path.startswith("/") else here / path
                parts = []
                outside = False
                for part in joined.parts:
                    if part in ("", "."):
                        continue
                    if part == "..":
                        if not parts:
                            outside = True
                            break
                        parts.pop()
                    else:
                        parts.append(part)
                target = "/".join(parts)
                if outside:
                    problems.append(f"{name}:{number}: {dest} leaves the repository")
                    continue
                if target not in tracked_files and target not in tracked_folders:
                    problems.append(f"{name}:{number}: {dest} is not a tracked file or folder")
                    continue
            else:
                target = name
            if anchor and target.endswith(".md") and target in tracked_files:
                if unquote(anchor) not in page_anchors(target):
                    problems.append(f"{name}:{number}: {dest} has no heading #{anchor} in {target}")
    return problems


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--root", default=Path(__file__).resolve().parents[1])
    parser.add_argument("files", nargs="*")
    args = parser.parse_args(argv)
    files = args.files or default_files(args.root)
    problems = check(args.root, files)
    for problem in problems:
        print(problem)
    if problems:
        print(f"{len(problems)} broken link(s) in {len(files)} file(s).")
        return 1
    print(f"Links fine in {len(files)} file(s).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
