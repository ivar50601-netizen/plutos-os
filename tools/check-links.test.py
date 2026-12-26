#!/usr/bin/env python3
"""Tests for tools/check-links.py. Run: python3 tools/check-links.test.py"""

import importlib.util
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("check_links", HERE / "check-links.py")
check_links = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check_links)


class Repo:
    """A throwaway git repository: files are tracked only when added."""

    def __init__(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        subprocess.run(["git", "init", "-q", str(self.root)], check=True)

    def write(self, name, text="", track=True):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        if track:
            subprocess.run(["git", "-C", str(self.root), "add", name], check=True)

    def problems(self, *files):
        return [p.split(": ", 1)[1] for p in check_links.check(self.root, list(files))]

    def close(self):
        self.tmp.cleanup()


class Links(unittest.TestCase):
    def setUp(self):
        self.repo = Repo()
        self.addCleanup(self.repo.close)

    def test_a_link_to_a_tracked_file_or_folder_passes(self):
        self.repo.write("docs/guide.md", "# Guide\n")
        self.repo.write("README.md", "[a](docs/guide.md) [b](docs/) [c](docs) [d](./docs/guide.md)\n")
        self.assertEqual(self.repo.problems("README.md"), [])

    def test_a_missing_file_fails_with_its_line(self):
        self.repo.write("README.md", "Intro\n\nSee [the guide](docs/guide.md).\n")
        found = check_links.check(self.repo.root, ["README.md"])
        self.assertEqual(len(found), 1)
        self.assertTrue(found[0].startswith("README.md:3: "), found[0])
        self.assertIn("docs/guide.md", found[0])

    def test_an_untracked_file_does_not_count(self):
        self.repo.write("notes.md", "# Notes\n", track=False)
        self.repo.write("README.md", "[notes](notes.md)\n")
        self.assertEqual(len(self.repo.problems("README.md")), 1)

    def test_relative_to_the_linking_file(self):
        self.repo.write("examples/a/README.md", "[b](../b/) [main](../../README.md)\n")
        self.repo.write("examples/b/app.py", "")
        self.repo.write("README.md", "# Top\n")
        self.assertEqual(self.repo.problems("examples/a/README.md"), [])

    def test_a_link_out_of_the_repository_fails(self):
        self.repo.write("README.md", "[up](../elsewhere.md)\n")
        self.assertEqual(len(self.repo.problems("README.md")), 1)

    def test_web_and_mail_links_are_skipped(self):
        self.repo.write(
            "README.md",
            "[a](https://example.org/x.md) [b](http://example.org) [c](mailto:someone@example.org)\n",
        )
        self.assertEqual(self.repo.problems("README.md"), [])

    def test_code_is_not_read_for_links(self):
        self.repo.write(
            "README.md",
            "```md\n[gone](gone.md)\n```\n\nUse `[x](nothing.md)` in text.\n\n    [indented](gone.md)\n",
        )
        self.assertEqual(self.repo.problems("README.md"), [])

    def test_images_titles_angle_brackets_and_spaces(self):
        self.repo.write("a picture.svg", "")
        self.repo.write("README.md", '![p](a%20picture.svg "A title") [q](<a picture.svg>)\n')
        self.assertEqual(self.repo.problems("README.md"), [])

    def test_reference_definitions_are_checked(self):
        self.repo.write("README.md", "[the guide][g]\n\n[g]: docs/guide.md\n")
        self.assertEqual(len(self.repo.problems("README.md")), 1)


class Anchors(unittest.TestCase):
    def setUp(self):
        self.repo = Repo()
        self.addCleanup(self.repo.close)

    def test_a_heading_on_the_same_page(self):
        self.repo.write(
            "README.md",
            "# Plutos\n\n## Ubuntu 26.04\n\n## The `pikko` command\n\n[a](#ubuntu-2604) [b](#the-pikko-command)\n",
        )
        self.assertEqual(self.repo.problems("README.md"), [])

    def test_a_missing_heading_fails(self):
        self.repo.write("README.md", "# Plutos\n\n[a](#install)\n")
        found = self.repo.problems("README.md")
        self.assertEqual(len(found), 1)
        self.assertIn("#install", found[0])

    def test_a_heading_on_another_page(self):
        self.repo.write("docs/guide.md", "# Guide\n\n## Start here\n")
        self.repo.write("README.md", "[ok](docs/guide.md#start-here) [bad](docs/guide.md#finish)\n")
        found = self.repo.problems("README.md")
        self.assertEqual(len(found), 1)
        self.assertIn("#finish", found[0])

    def test_repeated_headings_get_numbers(self):
        self.repo.write("README.md", "## Notes\n\n## Notes\n\n[a](#notes) [b](#notes-1)\n")
        self.assertEqual(self.repo.problems("README.md"), [])

    def test_setext_headings_and_html_ids(self):
        self.repo.write("README.md", 'Title\n=====\n\n<a id="here"></a>\n\n[a](#title) [b](#here)\n')
        self.assertEqual(self.repo.problems("README.md"), [])

    def test_headings_in_code_are_not_headings(self):
        self.repo.write("README.md", "```sh\n# not a heading\n```\n\n[a](#not-a-heading)\n")
        self.assertEqual(len(self.repo.problems("README.md")), 1)

    def test_links_and_emphasis_in_a_heading(self):
        self.repo.write(
            "README.md",
            "## The [protocol](https://example.org) and **you**\n\n[a](#the-protocol-and-you)\n",
        )
        self.assertEqual(self.repo.problems("README.md"), [])

    def test_anchors_on_other_kinds_of_file_are_not_checked(self):
        self.repo.write("ci.yml", "a: 1\n")
        self.repo.write("README.md", "[a](ci.yml#L1)\n")
        self.assertEqual(self.repo.problems("README.md"), [])


class Files(unittest.TestCase):
    def test_the_default_set(self):
        repo = Repo()
        self.addCleanup(repo.close)
        for name in [
            "README.md",
            "CONTRIBUTING.md",
            "SECURITY.md",
            "examples/timer/README.md",
            "core/README.md",
            "core/pap-schema/README.md",
            "core/pap-schema/NOTES.md",
            "desktop/README.md",
            "core/x/tests/fixtures/README.md",
        ]:
            repo.write(name, "# x\n")
        self.assertEqual(
            check_links.default_files(repo.root),
            [
                "CONTRIBUTING.md",
                "README.md",
                "core/README.md",
                "core/pap-schema/README.md",
                "examples/timer/README.md",
            ],
        )

    def test_the_command_exits_1_on_a_broken_link_and_0_without(self):
        repo = Repo()
        self.addCleanup(repo.close)
        repo.write("README.md", "[a](gone.md)\n")
        script = str(HERE / "check-links.py")
        bad = subprocess.run([sys.executable, script, "--root", str(repo.root)], capture_output=True, text=True)
        self.assertEqual(bad.returncode, 1, bad.stdout + bad.stderr)
        self.assertIn("README.md:1:", bad.stdout)
        repo.write("gone.md", "")
        good = subprocess.run([sys.executable, script, "--root", str(repo.root)], capture_output=True, text=True)
        self.assertEqual(good.returncode, 0, good.stdout + good.stderr)


if __name__ == "__main__":
    os.environ.setdefault("GIT_CONFIG_NOSYSTEM", "1")
    unittest.main()
