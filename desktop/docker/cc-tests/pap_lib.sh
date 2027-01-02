# shellcheck shell=bash
# shellcheck source-path=SCRIPTDIR
# PAP over rings on a live rig, for the tests that read real apps and the
# shell. Source after rig.sh, from the repository root. A session gives a Plutos
# app its systemd unit, and the shell will give it its rights (Task 24); the
# rig has neither, so this stands in for both.
#
# pap_build            build the helper, its driver and the probe into $1, under
#                      the names pikko-labwc knows them by. Sets DRIVE (the
#                      driver, as agentd) and PIKKO_INPUT_HELPER. Before rig_up:
#                      it tells labwc where apps' identities are.
# pap_admin_up         after rig_up: the probe as pikko-shell, setting rights
# pap_grant ID RIGHTS  see 1, see_text 2, act 4, pixels 8, teach 16
# pap_app_bin BIN      prints a program that runs BIN as a Plutos app would be
#                      run: in the unit of the app its first argument names
# pap_hook COMMAND     the test labwc's answer, e.g. pap_hook "pap count"
# pap_rings            one line for every ring labwc holds: the bytes ever
#                      written to it, and the memory it takes

pap_build() { # DIR
  PAP_DIR="$1"
  mkdir -p "$PAP_DIR/bin" "$PAP_DIR/cgroups"
  cargo build --quiet --manifest-path core/Cargo.toml -p pikko-wl-protocols --example probe
  cargo build --quiet --manifest-path core/Cargo.toml -p pikko-input-helper --features test-hooks --bins --examples
  cp "$PWD/core/target/debug/examples/probe" "$PAP_DIR/bin/pikko-shell"
  cp "$PWD/core/target/debug/examples/probe" "$PAP_DIR/bin/pap-conformance"
  cp "$PWD/core/target/debug/examples/drive" "$PAP_DIR/bin/agentd"
  # shellcheck disable=SC2034 # for tests
  DRIVE="$PAP_DIR/bin/agentd"
  export PIKKO_INPUT_HELPER="$PWD/core/target/debug/pikko-input-helper"
  export PIKKO_LABWC_TEST_CGROUP_DIR="$PAP_DIR/cgroups"
  export PIKKO_LABWC_TEST_SOCK="$PAP_DIR/hook.sock"
}

pap_admin_up() {
  mkfifo "$PAP_DIR/admin.in"
  exec 5<>"$PAP_DIR/admin.in"
  "$PAP_DIR/bin/pikko-shell" pap-admin <"$PAP_DIR/admin.in" >"$PAP_DIR/admin.out" 2>"$PAP_DIR/admin.err" &
  RIG_PIDS+=("$!")
  rig_wait "grep -q '\"bound\":true' '$PAP_DIR/admin.out'" 15 || {
    echo "pap_admin_up: the admin was not bound" >&2
    cat "$PAP_DIR/admin.err" >&2
    return 1
  }
}

pap_grant() { # ID RIGHTS
  local before
  before="$(grep -c '"done":"set"' "$PAP_DIR/admin.out" || true)"
  echo "set $1 $2 0" >&5
  rig_wait "[ \"\$(grep -c '\"done\":\"set\"' '$PAP_DIR/admin.out')\" -gt $before ]" 15 || {
    echo "pap_grant: no answer for $1" >&2
    return 1
  }
}

pap_app_bin() { # BIN
  cat >"$PAP_DIR/bin/as-app" <<E2
#!/usr/bin/env bash
case "\$1" in
  calculator) id=Calculator ;;
  clock) id=Clock ;;
  notes) id=Notes ;;
  files) id=Files ;;
  viewer) id=Viewer ;;
  office) id=Office ;;
  mail) id=Mail ;;
  messages) id=Messages ;;
  *) echo "as-app: no app \$1" >&2; exit 2 ;;
esac
printf '0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-pikko-org.pikkoos.%s@%s.service\n' "\$id" "\$\$" >"$PAP_DIR/cgroups/\$\$"
exec "$1" "\$@"
E2
  chmod +x "$PAP_DIR/bin/as-app"
  echo "$PAP_DIR/bin/as-app"
}

pap_hook() { # COMMAND
  python3 -I - "$PIKKO_LABWC_TEST_SOCK" "$1" <<'PY'
import socket, sys

s = socket.socket(socket.AF_UNIX)
s.settimeout(5)
s.connect(sys.argv[1])
s.sendall(sys.argv[2].encode() + b"\n")
print(s.makefile().readline().strip())
PY
}

pap_rings() {
  python3 -I - "$RIG_LABWC_PID" <<'PY'
import os, sys

folder = f"/proc/{sys.argv[1]}/fd"
for fd in os.listdir(folder):
    path = f"{folder}/{fd}"
    try:
        if not os.readlink(path).startswith("/memfd:pap-ring"):
            continue
        with open(path, "rb") as f:
            print(int.from_bytes(f.read(8), sys.byteorder), os.fstat(f.fileno()).st_blocks * 512)
    except OSError:
        pass
PY
}
