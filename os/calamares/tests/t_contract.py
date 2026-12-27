#!/usr/bin/env python3
"""The contract between the Calamares shims and the REAL `pikko-install` (plan Task 30A).

Task 30's rig tests (t_screens.sh) still run Calamares against a stub, because the rig has no
disk and no root; this file runs pikko-job's own code (argv_for, payload_for, run_stage,
failure_for) and prep.py's run_check against the real binary instead.

  PIKKO_INSTALL_BIN=BIN PIKKO_INSTALL_TEST_ROOT=DIR python3 -B t_contract.py
      unit tests. BIN must be a test build (feature fault-injection) so the test root keeps it
      away from every real disk; with an empty PIKKO_INSTALL_TEST_DISKS it names no disk at all.
  PIKKO_INSTALL_BIN=BIN python3 -B t_contract.py drive --choice FILE [--password-file F] [--show] [--capture FILE] STAGE...
      runs the stages one by one exactly as pikko-job does (used by os/docker/install-tests/
      t_cli.sh against loop disks) and prints `STAGE <id> <exit>`, then `SCREEN <title>` for
      the screen the job would show when a stage does not exit 0 (`SCREEN <title>`, `BODY
      <body>`). --show also prints the binary's JSON line (`LINE {...}`); --capture appends
      the binary's whole stdout and stderr to FILE.
"""
import importlib.util
import json
import os
import pathlib
import re
import subprocess
import sys
import tomllib
import unittest

HERE = pathlib.Path(__file__).resolve().parent
CAL = HERE.parent
REPO = CAL.parent.parent
sys.dont_write_bytecode = True
FIXTURE_PW = "contract-fixture-pw-Zq8!"  # throwaway


def load(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


job = load(CAL / "modules/pikko-job/main.py", "pikko_job")
prep = load(CAL / "modules/pikko-preflight/prep.py", "pikko_prep")
SCREENS = tomllib.loads((CAL / "copy/screens.toml").read_text(encoding="utf-8"))
BIN = os.environ.get("PIKKO_INSTALL_BIN", "")


class FakeGS:
    """Global storage as Calamares's users, locale and keyboard views leave it."""

    def __init__(self, password=None):
        self.d = {"localeConf": {"LANG": "en_US.UTF-8"}, "locationRegion": "Etc", "locationZone": "UTC",
                  "keyboardLayout": "us", "hostname": "pikko-test", "username": "tester",
                  "fullname": "Test Person"}
        if password is not None:
            self.d["password"] = password

    def contains(self, k):
        return k in self.d

    def value(self, k):
        return self.d[k]


def answers():
    return job.answers_from(FakeGS())


def run_bin(argv, payload):
    p = subprocess.run(argv, input=payload.encode(), capture_output=True, check=False)
    out = p.stdout.decode(errors="replace")
    lines = [ln for ln in out.splitlines() if ln.strip()]
    return p.returncode, (json.loads(lines[0]) if lines else None), out + p.stderr.decode(errors="replace")


@unittest.skipUnless(BIN and os.environ.get("PIKKO_INSTALL_TEST_ROOT"),
                     "needs PIKKO_INSTALL_BIN (a fault-injection build) and PIKKO_INSTALL_TEST_ROOT")
class Contract(unittest.TestCase):
    def setUp(self):
        self._install = job.INSTALL
        job.INSTALL = BIN

    def tearDown(self):
        job.INSTALL = self._install

    def test_exit_codes_are_the_same_on_both_sides(self):
        src = (REPO / "os/install/src/cli/args.rs").read_text(encoding="utf-8")
        consts = dict(re.findall(r"pub const ([A-Z_]+): i32 = (\d+);", src))
        self.assertEqual(int(consts["PLUG_IN"]), job.EXIT_PLUG_IN)
        self.assertEqual(int(consts["STICK"]), job.EXIT_STICK)
        self.assertEqual(int(consts["SECRETS"]), job.EXIT_SECRETS)
        self.assertEqual(int(consts["DONE"]), 0)
        self.assertEqual(int(consts["REFUSED"]), job.EXIT_REFUSED)
        # every pause has its own screen; a refusal its own; the rest is generic_failure
        for code, sid in ((20, "on_battery"), (21, "stick_removed")):
            self.assertEqual(job.failure_for(code, SCREENS)[0], SCREENS[sid]["title"])
        self.assertEqual(job.failure_for(3, SCREENS)[0], SCREENS["refused"]["title"])
        for code in (1, 2, 137):
            self.assertEqual(job.failure_for(code, SCREENS)[0], SCREENS["generic_failure"]["title"])

    def test_exit_22_shows_needs_secrets(self):
        self.assertEqual(job.failure_for(22, SCREENS)[0], SCREENS["needs_secrets"]["title"])

    def test_a_refusal_shows_the_clis_own_words(self):
        # No disk in the test root: Checks is refused in plain words, and the job shows them.
        choice = {"mode": "replace", "linux_mb": "0", "disk_id": "sda", "typed_name": "sda"}
        code, line = job.run_stage(job.argv_for("Checks", "replace"), job.payload_for(choice, answers(), FIXTURE_PW))
        self.assertEqual(code, 3)
        self.assertEqual(line["result"], "refused")
        title, body = job.failure_for(code, SCREENS, line)
        self.assertEqual(title, SCREENS["refused"]["title"])
        self.assertEqual(body, line["words"])
        self.assertIn("Nothing was changed", body)
        self.assertNotIn(FIXTURE_PW, json.dumps(line))

    def test_every_argv_the_job_builds_is_accepted(self):
        for mode in job.MODES:
            for stage in job.stages_for(mode):
                argv = job.argv_for(stage, mode, "/tmp/not-a-mount-point")
                code, line, _ = run_bin(argv, "")  # empty stdin: refused only for the stdin
                self.assertEqual(code, 2, argv)
                self.assertEqual(line["result"], "bad_request", argv)
                self.assertEqual(line.get("stage"), stage, f"argv {argv} itself was refused")
        # and one the job never builds is refused for the argv itself
        code, line, _ = run_bin([BIN, "stage", "Users"], "")
        self.assertEqual(code, 2)
        self.assertNotIn("stage", line)

    def test_the_jobs_payload_is_accepted_and_the_password_never_comes_back(self):
        choice = {"mode": "beside", "linux_mb": "40960", "disk_id": "sda", "typed_name": ""}
        payload = job.payload_for(choice, answers(), FIXTURE_PW)
        for stage in ("Checks", "Configure"):
            code, line, out = run_bin(job.argv_for(stage, "beside"), payload)
            self.assertNotEqual(code, 2, f"{stage}: the job's document was refused: {out}")
            self.assertNotEqual(line["result"], "bad_request")
            self.assertNotIn(FIXTURE_PW, out)
        # No disk is named in the test root, so nothing can start: refused in plain words.
        code, line, _ = run_bin(job.argv_for("Configure", "beside"), payload)
        self.assertEqual(code, 3)
        self.assertTrue(line["words"])
        # The same through the job's own runner (stderr thrown away, the JSON line kept).
        self.assertEqual(job.run_stage(job.argv_for("Checks", "beside"), payload)[0], 3)

    def test_advanced_target_must_be_a_mount_point(self):
        choice = {"mode": "advanced", "linux_mb": "0", "disk_id": "sda", "typed_name": ""}
        payload = job.payload_for(choice, answers(), None)
        code, line, _ = run_bin(job.argv_for("MountTarget", "advanced", "/tmp/not-a-mount-point"), payload)
        self.assertEqual(code, 2)
        self.assertIn("folder", line["words"])
        # a target outside Advanced is refused too
        beside = job.payload_for(dict(choice, mode="beside"), answers(), None)
        code, _, _ = run_bin([BIN, "stage", "MountTarget", "--target", "/proc"], beside)
        self.assertEqual(code, 2)

    def test_check_json_is_read_by_prep(self):
        out = prep.run_check(BIN)
        self.assertIsInstance(out, dict, "prep.py could not read check --json")
        # "disks": every drive to pick from, which prep.py passes on to the screens.
        self.assertEqual(set(out), {"refusals", "disk", "disks", "resume", "notes"})
        build = prep.build(out, SCREENS, tomllib.loads((CAL / "copy/words.toml").read_text(encoding="utf-8")))
        self.assertIsInstance(build["blocking"], list)
        self.assertIsInstance(build["disks"], list)
        if not out["disk"]:
            # no disk in the test root: the install is blocked in plain words
            self.assertFalse(build["install_enabled"])


def drive(args):
    """Runs stages exactly as pikko-job does, one exit code per stage."""
    choice_file, pw_file, show, capture, stages = None, None, False, None, []
    it = iter(args)
    for a in it:
        if a == "--choice":
            choice_file = next(it)
        elif a == "--password-file":
            pw_file = next(it)
        elif a == "--show":
            show = True
        elif a == "--capture":
            capture = next(it)
        else:
            stages.append(a)
    assert BIN and choice_file and stages, "drive --choice FILE [--password-file F] STAGE..."
    job.INSTALL = BIN
    choice = job.read_choice(choice_file)
    password = pathlib.Path(pw_file).read_text(encoding="utf-8") if pw_file else None
    payload = job.payload_for(choice, answers(), password)
    words = SCREENS
    target = choice.get("target")
    for stage in stages:
        argv = job.argv_for(stage, choice.get("mode"), target)
        if show or capture:
            code, line, out = run_bin(argv, payload)
            if capture:  # all of stdout and stderr, for the "never in a log" greps
                with open(capture, "a", encoding="utf-8") as f:
                    f.write(out)
            if show:
                print("LINE " + json.dumps(line), flush=True)
        else:
            code, line = job.run_stage(argv, payload)
        print(f"STAGE {stage} {code}", flush=True)
        if code != 0:
            title, body = job.failure_for(code, words, line)
            print(f"SCREEN {title}", flush=True)
            print(f"BODY {body}", flush=True)
            return 1
    return 0


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "drive":
        sys.exit(drive(sys.argv[2:]))
    unittest.main(verbosity=1)
