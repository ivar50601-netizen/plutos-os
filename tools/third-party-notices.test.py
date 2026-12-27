#!/usr/bin/env python3
"""Tests for tools/third-party-notices.py, with no network and no cargo.
Run: python3 tools/third-party-notices.test.py"""

import contextlib
import importlib.util
import io
import json
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("third_party_notices", HERE / "third-party-notices.py")
notices = importlib.util.module_from_spec(spec)
spec.loader.exec_module(notices)

# The start and the heading of the Apache-2.0 text, as crates ship it.
APACHE = (
    "\n                                 Apache License\n"
    "                           Version 2.0, January 2004\n"
    "                        http://www.apache.org/licenses/\n\n"
    "   TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION\n\n"
    "   1. Definitions.\n"
)
MIT = "MIT License\n\nCopyright (c) 2024 Someone\n\nPermission is hereby granted, free of charge..."


def entry(name, version="1.0.0", license="MIT", texts=(), url=""):
    return {"name": name, "version": version, "license": license, "url": url, "texts": list(texts)}


class Shorten(unittest.TestCase):
    def test_the_apache_text_becomes_a_pointer(self):
        self.assertEqual(notices.shorten(APACHE), notices.APACHE_REF)

    def test_other_texts_stay_whole(self):
        self.assertEqual(notices.shorten(MIT), MIT)
        # A text that only mentions Apache is not the licence itself.
        mention = "Licensed under the Apache License, Version 2.0, or the MIT licence, at your option."
        self.assertEqual(notices.shorten(mention), mention)


class LicenseTexts(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def write(self, name, text):
        (self.dir / name).write_bytes(text.encode())

    def test_licence_files_are_read_by_name_and_other_files_left_out(self):
        self.write("LICENSE-MIT", MIT)
        self.write("README.md", "not a licence")
        self.assertEqual(notices.license_texts(self.dir), [MIT])

    def test_duplicate_texts_are_kept_once(self):
        # LICENSE-APACHE and LICENSE both hold Apache-2.0: one pointer, not two.
        self.write("LICENSE-APACHE", APACHE)
        self.write("LICENSE", APACHE)
        self.write("COPYING", MIT)
        # In the order of the file names: COPYING, LICENSE, LICENSE-APACHE.
        self.assertEqual(notices.license_texts(self.dir), [MIT, notices.APACHE_REF])

    def test_windows_line_endings_become_plain_ones(self):
        self.write("LICENSE", MIT.replace("\n", "\r\n"))
        self.assertEqual(notices.license_texts(self.dir), [MIT])

    def test_a_licence_file_named_by_the_manifest_is_read_too(self):
        self.write("THIRD-PARTY.txt", MIT)
        self.assertEqual(notices.license_texts(self.dir, "THIRD-PARTY.txt"), [MIT])

    def test_a_missing_folder_has_no_texts(self):
        self.assertEqual(notices.license_texts(self.dir / "gone"), [])


class Write(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def run_write(self, entries):
        frag = self.dir / "frag.json"
        frag.write_text(json.dumps({f"{e['name']} {e['version']}": e for e in entries}))
        out = self.dir / "NOTICES.txt"
        notices.write([str(frag)], str(out))
        return out.read_text()

    def test_two_projects_with_the_same_licence_share_one_copy_of_it(self):
        text = self.run_write([
            entry("aaa-one", texts=[MIT]),
            entry("aaa-two", texts=[MIT.replace("\n\n", "\n")]),  # the same words, wrapped differently
            entry("aaa-three", license="BSD-3-Clause", texts=["BSD text"]),
        ])
        self.assertEqual(text.count("Permission is hereby granted"), 1)
        block = next(b for b in text.split("-" * 78) if "aaa-one" in b)
        self.assertIn("aaa-one 1.0.0 (MIT)", block)
        self.assertIn("aaa-two 1.0.0 (MIT)", block)
        self.assertNotIn("aaa-three", block)
        self.assertIn("aaa-three 1.0.0 (BSD-3-Clause)", text)

    def test_a_project_with_a_licence_but_no_text_points_to_spdx(self):
        text = self.run_write([entry("aaa-plain", license="Zlib")])
        self.assertIn("Licensed under Zlib. The full text is at https://spdx.org/licenses/", text)

    def test_a_project_with_neither_a_licence_nor_a_text_is_refused_by_name(self):
        for license in ("", "see its licence file", None):
            with self.subTest(license=license):
                with contextlib.redirect_stderr(io.StringIO()):
                    with self.assertRaises(SystemExit) as cm:
                        self.run_write([entry("aaa-nothing", "2.3.4", license=license)])
                self.assertNotIn(cm.exception.code, (0, None))
                self.assertIn("aaa-nothing 2.3.4", str(cm.exception.code))


if __name__ == "__main__":
    unittest.main(verbosity=2)
