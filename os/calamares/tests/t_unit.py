#!/usr/bin/env python3
"""Static and unit tests of the Calamares wiring (plan Task 30). No Calamares needed; run by
t_screens.sh. Test names follow the plan."""
import importlib.util
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import tomllib
import types
import unittest

HERE = pathlib.Path(__file__).resolve().parent
CAL = HERE.parent
REPO = CAL.parent.parent
sys.dont_write_bytecode = True

FIXTURE_PW = "correct-horse-fixture-Q7!"  # throwaway


def tomllib_free_yaml(frag):
    """Reads back the two preset values (JSON-quoted strings) from the YAML fragment."""
    out = {}
    for key in ("fullName", "loginName"):
        m = re.search(key + r":\n\s+value: (\".*\")\n", frag)
        out[key] = json.loads(m.group(1)) if m else None
    return out


def load(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


job = load(CAL / "modules/pikko-job/main.py", "pikko_job")
prep = load(CAL / "modules/pikko-preflight/prep.py", "pikko_prep")
SCREENS = tomllib.loads((CAL / "copy/screens.toml").read_text(encoding="utf-8"))
WORDS = tomllib.loads((CAL / "copy/words.toml").read_text(encoding="utf-8"))


def refusal_variants():
    src = (REPO / "os/install/src/refusal.rs").read_text(encoding="utf-8")
    body = src.split("pub enum Refusal {", 1)[1].split("\n}\n", 1)[0]
    return re.findall(r"^    ([A-Z][A-Za-z]+)\b", body, re.M)


def snake(v):
    return re.sub(r"(?<!^)(?=[A-Z])", "_", v).lower()


class Screens(unittest.TestCase):
    def test_every_hard_case_has_its_own_screen(self):
        need = ["on_battery", "bitlocker", "intel_rst", "disk_errors", "stick_removed", "generic_failure",
                "windows_hibernated", "not_enough_space", "bios_boot"]
        for sid in need:
            self.assertIn(sid, SCREENS, sid)
        for sid, s in SCREENS.items():
            for k in ("title", "body", "action"):
                self.assertTrue(isinstance(s.get(k), str) and s[k].strip(), f"{sid}.{k}")
        # one screen per Refusal variant of os/install, by its snake_case id
        variants = refusal_variants()
        self.assertGreaterEqual(len(variants), 10)
        for v in variants:
            self.assertIn(v, prep.SCREEN_OF, f"prep.py has no screen for Refusal::{v}")
            self.assertIn(prep.SCREEN_OF[v], SCREENS)
            if v != "NeedPower":
                self.assertEqual(prep.SCREEN_OF[v], snake(v).replace("bit_locker", "bitlocker"))
        self.assertEqual(set(prep.SCREEN_OF), set(variants))

    def test_copy_has_no_jargon(self):
        r = subprocess.run([sys.executable, "-B", str(HERE / "lint-copy.py")], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout)
        # and the lint really catches jargon (negative control)
        with tempfile.TemporaryDirectory() as d:
            f = pathlib.Path(d) / "bad.toml"
            f.write_text('[x]\ntitle = "Your GPT table"\nbody = "the initramfs"\naction = "ok"\n')
            r = subprocess.run([sys.executable, "-B", str(HERE / "lint-copy.py"), str(f)], capture_output=True, text=True)
            self.assertEqual(r.returncode, 1)
            self.assertIn("GPT", r.stdout)
            self.assertIn("initramfs", r.stdout)

    def test_words_cover_every_stage_and_the_finish_line(self):
        for st in job.STAGES:
            self.assertIn(st, WORDS["stages"])
        self.assertEqual(WORDS["finish"]["body"],
                         "Restart into Plutos OS. Remove the USB stick when the screen goes dark.")


def sequence_of(path):
    """(show lists, exec list) of a settings file in our own simple format."""
    text = pathlib.Path(path).read_text(encoding="utf-8")
    seq = text.split("\nsequence:\n", 1)[1].split("\n\n", 1)[0]
    shows, execs, cur = [], [], None
    for line in seq.splitlines():
        if line.startswith("- show:"):
            cur = []; shows.append(cur)
        elif line.startswith("- exec:"):
            cur = execs
        elif line.strip().startswith("- ") and cur is not None:
            cur.append(line.strip()[2:])
    return shows, execs


class Sequence(unittest.TestCase):
    def test_exec_sequence_has_no_users_job(self):
        shows, execs = sequence_of(CAL / "settings.conf")
        self.assertEqual(execs, ["pikko-job"])
        self.assertIn("users", shows[0])           # view only
        self.assertNotIn("users", execs)
        for banned in ("partition", "mount", "users", "unpackfs", "bootloader", "luksbootkeyfile"):
            self.assertNotIn(banned, execs)
        # the screens, in the planned order
        want = ["welcome", "notesqml@pikko-preflight", "keyboard", "locale", "users",
                "notesqml@pikko-choices", "notesqml@pikko-progress"]
        self.assertEqual(shows[0], want)
        self.assertEqual(shows[1], ["notesqml@pikko-finish"])
        # the assembled copies too
        with tempfile.TemporaryDirectory() as d:
            subprocess.run(["bash", str(CAL / "assemble.sh"), d + "/c"], check=True, capture_output=True)
            for f in ("settings.conf", "settings-stop.conf"):
                s, e = sequence_of(d + "/c/" + f)
                self.assertNotIn("users", e)
                self.assertNotIn("pikko-job", s[0])
            s, e = sequence_of(d + "/c/settings-stop.conf")
            self.assertEqual(s[0], ["welcome", "notesqml@pikko-preflight", "notesqml@pikko-choices"])
            self.assertEqual(e, [])
            s, e = sequence_of(d + "/c/settings.conf")
            self.assertEqual(e, ["pikko-job"])

    def test_advanced_run_has_its_own_partition_and_mount_modules(self):
        with tempfile.TemporaryDirectory() as d:
            subprocess.run(["bash", str(CAL / "assemble.sh"), d + "/c"], check=True, capture_output=True)
            s, e = sequence_of(d + "/c/settings-advanced.conf")
            self.assertEqual(s[0], ["keyboard", "locale", "users", "partition", "notesqml@pikko-progress"])
            self.assertEqual(e, ["partition", "mount", "pikko-job"])   # users stays view only (R11)
            self.assertEqual(s[1], ["notesqml@pikko-finish"])
            self.assertIn(d + "/c/mods", (pathlib.Path(d) / "c/settings-advanced.conf").read_text())
            for f in ("partition.conf", "mount.conf"):
                self.assertTrue((pathlib.Path(d) / "c/modules" / f).is_file(), f)
        # the ordinary sequence still has no partition or mount module
        _, execs = sequence_of(CAL / "settings.conf")
        self.assertEqual(execs, ["pikko-job"])

    def test_finish_page_stays_up(self):
        # quit-at-end: true quit Calamares the moment the job ended (seen in the rig), before the finish line
        self.assertRegex((CAL / "settings.conf").read_text(), r"(?m)^quit-at-end: false$")

    def test_users_view_gives_a_hostname_and_native_fields(self):
        users = (CAL / "stdconf/users.conf").read_text()
        self.assertIn("location: EtcFile", users)   # otherwise no `hostname` key (spike B P4)

    def test_password_fields_are_native_qt_static(self):
        # No web view anywhere in the installer: not in our QML, not in the sequence.
        bad = re.compile(r"WebView|WebEngine|WebKit|QtWebEngine|webview|XMLHttpRequest|http://|https://(?!plutos-os\.com/)", re.I)
        for p in CAL.rglob("*"):
            if p.is_file() and p.suffix in (".qml", ".conf", ".py", ".sh", ".js", ".desc", ".qss") and p.name != "t_unit.py":
                text = p.read_text(encoding="utf-8")
                m = bad.search(text)
                if p.name == "welcome.conf" and m and m.group(0) == "http://":
                    continue  # the unused internet-check URL points at a closed local port
                self.assertIsNone(m, f"{p.relative_to(CAL)}: {m and m.group(0)}")
        self.assertNotIn("webview", (CAL / "settings.conf").read_text().lower())
        # QML syntax slip that stopped the first rig run: a `;` straight after a closing brace
        for p in CAL.glob("modules/*/*.qml"):
            self.assertIsNone(re.search(r"\};", p.read_text()), p.name)
        # No password field of ours: the only password entry is the users module's own (Qt widgets).
        for p in CAL.glob("modules/*/*.qml"):
            self.assertNotIn("echoMode", p.read_text(), p.name)
            self.assertNotIn("PasswordField", p.read_text(), p.name)


class Palette(unittest.TestCase):
    def test_palette_matches_tokens(self):
        # Every colour is one the desktop draws: a role of tokens.css, or a value its own
        # stylesheets use (the edge of a card that lies over something, the line of a field).
        tokens = REPO / "desktop/ui/packages/app/src/tokens.css"
        if not tokens.exists():
            print("SKIP palette_matches_tokens: desktop/ui/packages/app/src/tokens.css does not exist yet "
                  "(SP1 Task 8 is not on this branch); palette.toml holds the prototype-board colours")
            return
        pal = tomllib.loads((CAL / "branding/pikko/palette.toml").read_text())["colors"]
        css = tokens.read_text().upper()
        # The desktop's stylesheets: its own (src) and its shared packages (tokens.css and the
        # components), never a dependency's.
        sheets = [p for d in ("desktop/ui/src", "desktop/ui/packages") for p in (REPO / d).rglob("*.css")
                  if "node_modules" not in p.parts]
        drawn = " ".join(p.read_text(encoding="utf-8").upper() for p in sheets)
        for k, v in pal.items():
            self.assertIn(v.upper(), drawn, f"palette {k}={v} is not a colour the desktop draws")
        # the main colours are roles, not one-off values
        for k in ("page", "ink", "quiet", "hairline", "brand", "working", "needs_you"):
            self.assertIn(pal[k].upper(), css, f"palette {k}={pal[k]} is not in tokens.css")

    def test_every_colour_in_branding_is_in_the_palette(self):
        pal = {v.upper() for v in tomllib.loads((CAL / "branding/pikko/palette.toml").read_text())["colors"].values()}
        for name in ("branding.desc", "stylesheet.qss", "show.qml", "calamares-sidebar.qml"):
            for hexv in re.findall(r"#[0-9A-Fa-f]{6}\b", (CAL / "branding/pikko" / name).read_text()):
                self.assertIn(hexv.upper(), pal, f"{name}: {hexv}")
        for q in CAL.glob("modules/*/*.qml"):
            self.assertEqual(re.findall(r"#[0-9A-Fa-f]{6}\b", q.read_text()), [], f"{q.name} hard-codes a colour")


class FakeGS:
    def __init__(self, d): self.d = d
    def contains(self, k): return k in self.d
    def value(self, k): return self.d[k]


def fake_libcalamares(gs, log):
    m = types.ModuleType("libcalamares")
    m.globalstorage = FakeGS(gs)
    m.job = types.SimpleNamespace(setprogress=lambda x: log.append(("progress", x)),
                                  working_path=str(CAL / "modules/pikko-job"))
    m.utils = types.SimpleNamespace(debug=lambda s: log.append(("debug", s)),
                                    warning=lambda s: log.append(("warn", s)),
                                    obscure=lambda s: s)
    return m


class UnfinishedInstall(unittest.TestCase):
    def test_check_reports_an_unfinished_install_softly(self):
        check = {"refusals": [{"UnfinishedInstall": {"leftover_mb": 40960}}],
                 "disk": {"id": "sda", "name": "Disk", "size_mb": 200000, "free": [{"start_mb": 1, "size_mb": 50000}],
                          "partitions": [{"node": "sda2", "kind": {"WindowsNtfs": {"used_mb": 1}}}]},
                 "resume": None, "notes": []}
        d = prep.build(check, SCREENS, WORDS)
        self.assertTrue(d["install_enabled"], "Replace stays possible")
        self.assertFalse(d["beside_enabled"], "Beside would only be refused again")
        soft = [x for x in d["soft"] if x["id"] == "unfinished_install"]
        self.assertEqual(len(soft), 1)
        self.assertIn("40 GB", soft[0]["body"])
        self.assertIn("Replace", soft[0]["body"])


class UnfinishedReplace(unittest.TestCase):
    def test_a_replace_attempt_gets_replace_words_not_keep_windows(self):
        check = {"refusals": [{"UnfinishedInstall": {"leftover_mb": 41000, "replace_started": True}}],
                 "disk": {"id": "sda", "name": "Disk", "size_mb": 200000, "free": [], "partitions": []},
                 "resume": None, "notes": []}
        d = prep.build(check, SCREENS, WORDS)
        ids = [x["id"] for x in d["soft"]]
        self.assertIn("unfinished_replace", ids)
        self.assertNotIn("unfinished_install", ids)
        body = [x for x in d["soft"] if x["id"] == "unfinished_replace"][0]["body"]
        self.assertNotIn("To keep Windows", body)
        self.assertIn("Replace", body)
        self.assertTrue(d["install_enabled"])
        self.assertFalse(d["beside_enabled"])


class Job(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.choice = pathlib.Path(self.tmp.name) / "choice.ini"
        self.done = pathlib.Path(self.tmp.name) / "done"
        job.CHOICE, job.DONE = str(self.choice), str(self.done)
        self.gs = {"password": FIXTURE_PW, "username": "tester", "fullname": "Test User",
                   "hostname": "pikko-test", "keyboardLayout": "us", "locationRegion": "Europe",
                   "locationZone": "London", "localeConf": {"LANG": "en_GB.UTF-8"}}
        self.log = []
        sys.modules["libcalamares"] = fake_libcalamares(self.gs, self.log)
        self.calls = []

    def tearDown(self):
        sys.modules.pop("libcalamares", None)
        self.tmp.cleanup()

    def write_choice(self, **kw):
        lines = ["[pikko]"] + [f'{k}="{v}"' if isinstance(v, str) else f"{k}={v}" for k, v in kw.items()]
        self.choice.write_text("\n".join(lines) + "\n")

    def fake(self, fail_at=None, code=1):
        def f(argv, payload):
            self.calls.append((argv, payload))
            return code if fail_at and argv[2] == fail_at else 0
        return f

    def test_stages_run_in_order_with_fixed_argv_and_secrets_on_stdin_only(self):
        self.write_choice(mode="beside", linux_mb=102400, disk_id="d1", typed_name="")
        self.assertIsNone(job.run(self.fake()))
        self.assertEqual([c[0][2] for c in self.calls], job.STAGES)
        for argv, payload in self.calls:
            self.assertEqual(argv[:2], [job.INSTALL, "stage"])
            self.assertEqual(len(argv), 3)                      # no --target outside Advanced
            self.assertNotIn(FIXTURE_PW, " ".join(argv))
            doc = json.loads(payload)
            self.assertEqual(doc["secrets"]["account_password"], FIXTURE_PW)
            self.assertEqual(doc["answers"]["login"], "tester")
            self.assertEqual(doc["answers"]["locale"], "en_GB.UTF-8")
            self.assertEqual(doc["answers"]["timezone"], "Europe/London")
            self.assertIs(doc["answers"]["encrypt"], False)
            self.assertEqual(doc["linux_mb"], 102400)
        # no secret anywhere in what the job logged, and "users" never appears as a stage
        self.assertNotIn(FIXTURE_PW, json.dumps(self.log))
        self.assertNotIn("users", [c[0][2].lower() for c in self.calls])
        self.assertTrue(self.done.exists())
        progress = [v for k, v in self.log if k == "progress"]
        self.assertEqual(progress, sorted(progress))

    def test_get_test_builds_is_off_unless_the_box_was_ticked(self):
        for ticked, want in ((None, False), ("false", False), ("true", True)):
            self.calls.clear()
            kw = dict(mode="beside", linux_mb=102400, disk_id="d1", typed_name="")
            if ticked is not None:
                kw["testing"] = ticked
            self.write_choice(**kw)
            self.assertIsNone(job.run(self.fake()))
            for _, payload in self.calls:
                self.assertIs(json.loads(payload)["answers"]["testing"], want)

    def test_get_test_builds_is_a_checkbox_that_starts_off_and_has_its_words(self):
        qml = (CAL / "modules/pikko-choices/pikko-choices.qml").read_text(encoding="utf-8")
        words = tomllib.loads((CAL / "copy/words.toml").read_text(encoding="utf-8"))["choices"]
        self.assertEqual(words["testing_label"], "Get test builds (for testing Plutos)")
        self.assertTrue(words["testing_body"])
        self.assertRegex(qml, r"id: testingBox\s+text: root\.w\.testing_label\s+checked: false")
        self.assertIn("property bool testing: false", qml)
        self.assertIn("choice.testing = root.selected !== \"try\" && testingBox.checked", qml)

    def test_try_runs_nothing(self):
        self.write_choice(mode="try")
        self.assertIsNone(job.run(self.fake()))
        self.assertEqual(self.calls, [])
        self.assertFalse(self.done.exists())

    def test_no_choice_or_unconfirmed_replace_is_refused_in_plain_words(self):
        for mode in ("none", "bogus"):
            self.write_choice(mode=mode)
            r = job.run(self.fake())
            self.assertEqual(r[0], SCREENS["generic_failure"]["title"])
        self.assertEqual(self.calls, [])
        self.choice.unlink()
        self.assertIsNotNone(job.run(self.fake()))

    def test_advanced_skips_our_disk_stages_and_passes_the_mount_target(self):
        self.write_choice(mode="advanced")
        mnt = self.tmp.name
        self.gs["rootMountPoint"] = mnt
        job.mount_points = lambda path=None: {os.path.realpath(mnt)}
        self.assertIsNone(job.run(self.fake()))
        got = [c[0] for c in self.calls]
        self.assertEqual([a[2] for a in got], ["Checks", "MountTarget", "CopySystem", "Configure", "Bootloader", "Finish"])
        mt = [a for a in got if a[2] == "MountTarget"][0]
        self.assertEqual(mt[3:], ["--target", mnt])
        self.assertTrue(all(len(a) == 3 for a in got if a[2] != "MountTarget"))

    def test_advanced_refuses_a_target_that_is_not_a_mount_point(self):
        self.write_choice(mode="advanced")
        for bad in (None, "relative/dir", "/", "/etc/../etc", self.tmp.name):
            self.calls.clear()
            if bad is None:
                self.gs.pop("rootMountPoint", None)
            else:
                self.gs["rootMountPoint"] = bad
            job.mount_points = lambda path=None: {"/mnt/real-mount"}
            r = job.run(self.fake())
            self.assertIsNotNone(r, bad)
            self.assertEqual(self.calls, [], bad)

    def test_advanced_is_offered_on_the_choices_screen_and_says_it_is_a_separate_step(self):
        qml = (CAL / "modules/pikko-choices/pikko-choices.qml").read_text(encoding="utf-8")
        words = tomllib.loads((CAL / "copy/words.toml").read_text(encoding="utf-8"))["choices"]
        self.assertIn('key: "advanced"', qml)
        self.assertEqual(words["advanced_title"], "Advanced")
        self.assertRegex(words["advanced_body"], r"(?i)separate")
        self.assertIn("partition tool", words["advanced_body"])
        self.assertTrue(words["advanced_button"])
        # only an armed choice (the button) saves mode advanced, like Replace
        self.assertIn("advancedArmed", qml)

    def test_the_old_pc_screen_offers_replace_or_advanced(self):
        screens = tomllib.loads((CAL / "copy/screens.toml").read_text(encoding="utf-8"))
        self.assertIn("Advanced", screens["no_uefi_windows"]["body"])
        self.assertIn("replace the whole drive", screens["no_uefi_windows"]["body"])

    def test_failure_stops_and_speaks_plainly(self):
        self.write_choice(mode="replace", typed_name="Disk 1", disk_id="d1", linux_mb=0)
        r = job.run(self.fake(fail_at="Format", code=1))
        self.assertEqual(r[0], SCREENS["generic_failure"]["title"])
        self.assertEqual([c[0][2] for c in self.calls], ["Checks", "SavePtable", "CreatePartitions", "Format"])
        self.assertFalse(self.done.exists())
        self.assertNotIn(FIXTURE_PW, json.dumps(r))

    def test_paused_exit_codes_map_to_their_own_screens(self):
        self.write_choice(mode="beside", linux_mb=1)
        r = job.run(self.fake(fail_at="CopySystem", code=job.EXIT_STICK))
        self.assertEqual(r[0], SCREENS["stick_removed"]["title"])
        r = job.run(self.fake(fail_at="Checks", code=job.EXIT_PLUG_IN))
        self.assertEqual(r[0], SCREENS["on_battery"]["title"])
        self.assertNotIn("{percent}", r[1])

    def fake_line(self, fail_at, code, line):
        def f(argv, payload):
            self.calls.append((argv, payload))
            return (code, line) if argv[2] == fail_at else (0, {"result": "done"})
        return f

    def test_exit_3_shows_the_planners_own_words(self):
        # A refusal changed nothing: the person reads the planner's own words, never the
        # failure screen's "put things back".
        self.write_choice(mode="replace", typed_name="disk 1", disk_id="d1", linux_mb=0)
        line = {"stage": "Checks", "result": "refused", "refusal": "DiskNameMismatch",
                "words": "PLANNER WORDS: type the name again."}
        r = job.run(self.fake_line("Checks", 3, line))
        self.assertEqual(r, (SCREENS["disk_name_mismatch"]["title"], line["words"]))
        self.assertEqual([c[0][2] for c in self.calls], ["Checks"])
        # tagged refusal ({"Variant": {...}}) and a refusal with no screen of its own
        line2 = dict(line, refusal={"NotEnoughSpace": {"need_mb": 1, "have_mb": 0}})
        self.assertEqual(job.run(self.fake_line("Checks", 3, line2))[0], SCREENS["not_enough_space"]["title"])
        line3 = {"stage": "Format", "result": "refused", "words": "An earlier step has not finished."}
        r = job.run(self.fake_line("Checks", 3, line3))
        self.assertEqual(r, (SCREENS["refused"]["title"], line3["words"]))
        # no words at all: the refused screen's own body, still never the failure one
        r = job.run(self.fake_line("Checks", 3, None))
        self.assertEqual(r, (SCREENS["refused"]["title"], SCREENS["refused"]["body"]))
        self.assertNotIn("put things back", r[1])

    def test_every_refusal_gets_its_own_title_from_preps_mapping(self):
        # The job and prep.py name the screens the same way (BitLocker is bitlocker, not bit_locker).
        self.assertEqual(job.SCREEN_OF, prep.SCREEN_OF)
        self.write_choice(mode="beside", linux_mb=1)
        for variant, sid in prep.SCREEN_OF.items():
            line = {"result": "refused", "refusal": variant, "words": "W " + variant}
            r = job.run(self.fake_line("Checks", 3, line))
            self.assertEqual(r, (SCREENS[sid]["title"], "W " + variant), variant)

    def test_exit_1_uses_the_installers_words_and_claims_no_rollback_itself(self):
        self.assertNotIn("put things back", SCREENS["generic_failure"]["body"])
        self.write_choice(mode="beside", linux_mb=1)
        words = "The install stopped, so Plutos put the drive back the way it was."
        r = job.run(self.fake_line("CopySystem", 1, {"result": "failed", "words": words}))
        self.assertEqual(r, (SCREENS["generic_failure"]["title"], words))
        r = job.run(self.fake_line("CopySystem", 137, None))
        self.assertEqual(r, (SCREENS["generic_failure"]["title"], SCREENS["generic_failure"]["body"]))

    def test_run_stage_reads_the_one_json_line(self):
        d = pathlib.Path(self.tmp.name)
        fake = d / "fake-install"
        fake.write_text('#!/bin/sh\ncat >/dev/null\necho \'{"result": "refused", "words": "W"}\'\n'
                        'echo "noise on stderr" >&2\nexit 3\n')
        fake.chmod(0o755)
        self.assertEqual(job.run_stage([str(fake), "stage", "Checks"], "{}"), (3, {"result": "refused", "words": "W"}))
        fake.write_text('#!/bin/sh\ncat >/dev/null\necho not-json\nexit 1\n')
        self.assertEqual(job.run_stage([str(fake), "stage", "Checks"], "{}"), (1, None))

    def test_exit_22_shows_needs_secrets(self):
        # pikko-install exits 22 when a stage needs the password and it was not given (R11).
        self.assertEqual(job.EXIT_SECRETS, 22)
        self.assertIn("needs_secrets", SCREENS)
        self.write_choice(mode="beside", linux_mb=1)
        r = job.run(self.fake(fail_at="Configure", code=job.EXIT_SECRETS))
        self.assertEqual(r[0], SCREENS["needs_secrets"]["title"])
        self.assertNotEqual(r[0], SCREENS["generic_failure"]["title"])
        self.assertNotIn(FIXTURE_PW, json.dumps(r))

    def test_run_stage_hands_the_payload_over_on_stdin_only(self):
        d = pathlib.Path(self.tmp.name)
        fake = d / "fake-install"
        fake.write_text('#!/bin/sh\necho "$@" > "%s/argv"\ncat > "%s/stdin"\nexit 0\n' % (d, d))
        fake.chmod(0o755)
        env_before = dict(os.environ)
        code, line = job.run_stage([str(fake), "stage", "Configure"], job.payload_for({"mode": "beside"}, {"login": "t"}, FIXTURE_PW))
        self.assertEqual((code, line), (0, None))
        self.assertEqual((d / "argv").read_text().strip(), "stage Configure")
        self.assertIn(FIXTURE_PW, (d / "stdin").read_text())
        self.assertEqual(env_before, dict(os.environ))
        for f in d.iterdir():
            if f.name != "stdin":
                self.assertNotIn(FIXTURE_PW, f.read_text(errors="ignore") if f.is_file() else "")


def disk(free_mb, windows=True, uefi=True):
    parts = [{"node": "nvme0n1p1", "start_mb": 1, "size_mb": 260, "kind": "Esp", "encrypted": "No"}]
    if windows:
        parts.append({"node": "nvme0n1p3", "start_mb": 300, "size_mb": 200000,
                      "kind": {"WindowsNtfs": {"used_mb": 90000}}, "encrypted": "No"})
    return {"id": "d1", "name": "Fixture disk 512 GB", "size_mb": 512000, "table": "Gpt", "partitions": parts,
            "free": [{"start_mb": 200300, "size_mb": free_mb}, {"start_mb": 500000, "size_mb": 100}],
            "removable": False, "uefi_boot": uefi}


class Prep(unittest.TestCase):
    def build(self, check):
        return prep.build(check, SCREENS, WORDS)

    def test_clean_computer_shows_choices_and_the_slider_limit(self):
        d = self.build({"refusals": [], "disk": disk(120000), "resume": None})
        self.assertEqual(d["blocking"], [])
        self.assertTrue(d["install_enabled"] and d["beside_enabled"])
        self.assertEqual(d["disk"]["free_mb"], 120000)       # the largest extent, not the sum
        self.assertEqual(d["disk"]["windows_node"], "nvme0n1p3")

    def test_not_enough_space_is_soft_and_offers_replace(self):
        d = self.build({"refusals": [{"NotEnoughSpace": {"need_mb": 40960, "have_mb": 5000}}], "disk": disk(5000)})
        self.assertEqual(d["blocking"], [])
        self.assertTrue(d["install_enabled"])
        self.assertFalse(d["beside_enabled"])
        self.assertEqual([s["id"] for s in d["soft"]], ["not_enough_space"])
        body = d["soft"][0]["body"]
        self.assertIn("Shrink Volume", body)
        self.assertIn("Replace", body)
        self.assertIn("40 GB", body)
        self.assertNotIn("{", body)

    def test_too_little_room_without_a_refusal_is_still_caught(self):
        d = self.build({"refusals": [], "disk": disk(2048)})
        self.assertFalse(d["beside_enabled"])
        self.assertEqual([s["id"] for s in d["soft"]], ["not_enough_space"])

    def test_hard_refusals_block_and_keep_their_order(self):
        d = self.build({"refusals": ["BitLocker", {"NeedPower": {"percent": 31}}, "BiosBoot"], "disk": disk(120000)})
        self.assertEqual([b["id"] for b in d["blocking"]], ["bios_boot", "bitlocker", "on_battery"])
        self.assertFalse(d["install_enabled"] or d["beside_enabled"])
        self.assertIn("31%", d["blocking"][2]["body"])

    def test_a_failed_check_blocks_with_the_generic_screen(self):
        d = self.build(None)
        self.assertEqual([b["id"] for b in d["blocking"]], ["generic_failure"])
        self.assertFalse(d["install_enabled"])

    def test_resume_is_passed_through_without_secrets(self):
        r = {"done": ["Checks", "SavePtable"], "answers": {"login": "tester"}}
        d = self.build({"refusals": [], "disk": disk(120000), "resume": r})
        self.assertEqual(d["resume"], r)

    def test_a_missing_pikko_install_is_a_blocked_check_not_a_crash(self):
        self.assertIsNone(prep.run_check("/nonexistent/pikko-install"))

    def test_resume_prefills_the_users_view_through_calamares_presets(self):
        ans = {"full_name": 'Resume "Person"', "login": "resumer", "hostname": "x", "picture": None}
        with tempfile.TemporaryDirectory() as d:
            chk = pathlib.Path(d) / "check.json"
            chk.write_text(json.dumps({"refusals": [], "disk": disk(120000),
                                       "resume": {"done": ["Checks"], "answers": ans}}))
            self.assertEqual(prep.main(["--out", d + "/o", "--check-json", str(chk)]), 0)
            frag = (pathlib.Path(d) / "o/users-presets.conf").read_text()
            self.assertNotIn("password", frag.lower())
            import re as _re
            doc = tomllib_free_yaml(frag)
            self.assertEqual(doc["fullName"], ans["full_name"])
            self.assertEqual(doc["loginName"], "resumer")
            self.assertIn("editable: true", frag)

    def test_old_windows_boot_still_enables_replace_and_advanced_but_not_beside(self):
        d = self.build({"refusals": ["NoUefiWindows"], "disk": disk(120000)})
        self.assertTrue(d["install_enabled"])
        self.assertFalse(d["beside_enabled"])
        self.assertEqual([x["id"] for x in d["soft"]], ["no_uefi_windows"])

    def test_next_run_is_advanced_only_when_the_armed_choice_was_saved(self):
        with tempfile.TemporaryDirectory() as t:
            ini = pathlib.Path(t) / "choice.ini"
            self.assertEqual(prep.next_run(str(ini)), "done")
            for body, want in (('mode="advanced"', "advanced"), ('mode="replace"', "done"),
                               ('mode="none"', "done"), ('mode="advanced "', "done")):
                ini.write_text("[pikko]\n" + body + "\n")
                self.assertEqual(prep.next_run(str(ini)), want, body)
            ini.write_text("[pikko]\nmode=advanced\n")
            self.assertEqual(prep.next_run(str(ini)), "advanced")

    def test_launcher_starts_the_advanced_run_after_the_first(self):
        # A QML view cannot close Calamares (ViewManager.quit() does nothing, seen in the rig), so
        # run-calamares watches for the armed choice and stops the first run, then the launcher
        # starts the second.
        sh = (CAL / "pikko-installer").read_text()
        self.assertEqual(sh.count("sh \"$SRC/run-calamares\""), 2)
        self.assertIn("settings-advanced.conf", sh)
        self.assertLess(sh.index("settings-advanced.conf"), sh.rindex("sh \"$SRC/run-calamares\""))
        self.assertLess(sh.rindex("run-calamares"), sh.index("systemctl reboot"))
        rc = (CAL / "run-calamares").read_text()
        self.assertIn("--next", rc)
        self.assertIn("kill", rc)
        self.assertNotIn("kill -9", rc)
        self.assertNotIn("closeInstaller()", (CAL / "modules/pikko-choices/pikko-choices.qml").read_text().split("function closeInstaller")[1].split("\n", 1)[1])

    def test_run_calamares_stops_the_first_run_when_advanced_is_armed(self):
        with tempfile.TemporaryDirectory() as t:
            t = pathlib.Path(t)
            (t / "bin").mkdir()
            fake = t / "bin" / "calamares"
            fake.write_text("#!/bin/sh\necho started >> %s/log\nwhile :; do sleep 0.2; done\n" % t)
            fake.chmod(0o755)
            env = dict(os.environ, PATH=str(t / "bin") + ":" + os.environ["PATH"])
            (t / "choice.ini").write_text('[pikko]\nmode="none"\n')
            p = subprocess.Popen(["sh", str(CAL / "run-calamares"), "watch", str(t), str(t / "cfg")], env=env)
            import time
            time.sleep(1.0)
            self.assertIsNone(p.poll())                       # still running: nothing armed
            (t / "choice.ini").write_text('[pikko]\nmode="advanced"\n')
            self.assertEqual(p.wait(timeout=10), 0)           # stopped by the watcher
            # the second run (mode "once") is never stopped, whatever the file says
            p2 = subprocess.Popen(["sh", str(CAL / "run-calamares"), "once", str(t), str(t / "cfg")], env=env, start_new_session=True)
            time.sleep(1.5)
            self.assertIsNone(p2.poll())
            os.killpg(p2.pid, 15); p2.wait(timeout=10)

    def test_no_resume_means_no_presets_file(self):
        with tempfile.TemporaryDirectory() as d:
            chk = pathlib.Path(d) / "check.json"
            chk.write_text(json.dumps({"refusals": [], "disk": disk(120000)}))
            prep.main(["--out", d + "/o", "--check-json", str(chk)])
            self.assertFalse((pathlib.Path(d) / "o/users-presets.conf").exists())

    def test_calamares_has_the_qt_wayland_shell_plugin(self):
        # The window is Qt on Wayland: without qt6-wayland (the xdg-shell plugin) Calamares dies with
        # "No shell integration named xdg-shell found" and the installer never opens (seen in QEMU).
        os_dir = CAL.parent
        self.assertRegex((os_dir / "image/packages.list").read_text(), r"(?m)^qt6-wayland\b")
        self.assertIn("qt6-wayland", (os_dir / "packaging/pikko-live/control.in").read_text())

    def test_every_qml_module_the_pages_import_is_installed(self):
        # Calamares only depends on QtQuick; the pages' other imports are separate Ubuntu packages.
        os_dir = CAL.parent
        have = (os_dir / "image/packages.list").read_text() + (os_dir / "packaging/pikko-live/control.in").read_text()
        want = {"QtQuick.Layouts": "qml6-module-qtquick-layouts", "QtQuick.Controls": "qml6-module-qtquick-controls", "QtCore": "qml6-module-qtcore"}
        used = "".join(q.read_text() for q in CAL.glob("modules/*/*.qml"))
        for imp, pkg in want.items():
            if re.search(r"(?m)^import %s\b" % re.escape(imp), used):
                self.assertIn(pkg, have, imp)

    def test_launcher_opens_the_window_on_the_apps_socket(self):
        sh = (CAL / "pikko-installer").read_text()
        self.assertIn("pikko/apps.env", sh)
        self.assertNotIn("trusted.env\" 2>", sh)

    def test_launcher_appends_the_presets_to_the_users_config(self):
        text = (CAL / "pikko-installer").read_text()
        self.assertIn("users-presets.conf", text)
        self.assertIn('>> "$RUN/cfg/modules/users.conf"', text)

    def test_main_writes_prep_files(self):
        with tempfile.TemporaryDirectory() as d:
            chk = pathlib.Path(d) / "check.json"
            chk.write_text(json.dumps({"refusals": [], "disk": disk(120000)}))
            self.assertEqual(prep.main(["--out", d + "/o", "--check-json", str(chk)]), 0)
            self.assertTrue(json.loads((pathlib.Path(d) / "o/prep.json").read_text())["install_enabled"])
            self.assertTrue((pathlib.Path(d) / "o/prep.js").read_text().startswith(".pragma library"))


if __name__ == "__main__":
    unittest.main(verbosity=2)
