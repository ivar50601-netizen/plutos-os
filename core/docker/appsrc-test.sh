#!/bin/bash
# Real-libflatpak checks for pikko-appsrc-helper, against the file:// fixture repo.
# Run inside the image built from core/docker/appsrc.Dockerfile, with --network none.
set -u
H=pikko-appsrc-helper
ID=org.pikko.Fixture
export PIKKO_FLATHUB_URL=file:///opt/fixture/fixture.flatpakrepo
FAILS=0
# libflatpak asks the system bus about parental controls before an install; the image has no
# system bus, so give it a private one with no services (the same answer a device without
# malcontent gives).
export DBUS_SYSTEM_BUS_ADDRESS=$(dbus-daemon --session --fork --print-address)
ok()   { echo "ok   $1"; }
fail() { echo "FAIL $1: $2"; FAILS=$((FAILS+1)); }

fresh() {   # a clean user installation for every check
  W=$(mktemp -d)
  export HOME=$W XDG_DATA_HOME=$W/data XDG_CONFIG_HOME=$W/config XDG_CACHE_HOME=$W/cache XDG_RUNTIME_DIR=$W/run
  mkdir -p "$XDG_DATA_HOME" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME" "$XDG_RUNTIME_DIR"; chmod 700 "$XDG_RUNTIME_DIR"
}
last() { tail -n 1; }
jq_py() { python3 -c "import sys,json; d=json.loads(sys.stdin.read()); $1"; }

# search_finds_the_fixture_app_with_a_name_and_a_real_icon_file
fresh
$H refresh >/dev/null
OUT=$($H search fixture); RC=$?
LAST=$(echo "$OUT" | last)
ICON=$(echo "$LAST" | jq_py 'print(d["ok"][0].get("icon") or "")' 2>/dev/null)
NAME=$(echo "$LAST" | jq_py 'print(d["ok"][0]["name"])' 2>/dev/null)
GOT=$(echo "$LAST" | jq_py 'print(d["ok"][0]["app"]["id"])' 2>/dev/null)
if [ "$RC" = 0 ] && [ "$GOT" = "$ID" ] && [ -n "$NAME" ] && [ -n "$ICON" ] && [ -f "$ICON" ] \
   && [ "$(head -c 4 "$ICON" | tail -c 3)" = "PNG" ]; then
  ok "search_finds_the_fixture_app_with_a_name_and_a_real_icon_file ($NAME)"
else
  fail search_finds_the_fixture_app_with_a_name_and_a_real_icon_file "rc=$RC out=$OUT icon=$ICON"
fi

# plan_reports_nonzero_download_and_installed_sizes_and_permission_lines
fresh
$H refresh >/dev/null
OUT=$($H plan flatpak $ID); RC=$?
LAST=$(echo "$OUT" | last)
CHECK=$(echo "$LAST" | jq_py 'o=d["ok"]; print("yes" if o["download_size"]>0 and o["installed_size"]>0 and len(o["permissions"])>0 and len(o["answers"])>0 and o["needs_snapd"] is False else "no")' 2>/dev/null)
if [ "$RC" = 0 ] && [ "$CHECK" = yes ]; then ok plan_reports_nonzero_download_and_installed_sizes_and_permission_lines
else fail plan_reports_nonzero_download_and_installed_sizes_and_permission_lines "rc=$RC out=$OUT"; fi
# a plan downloads nothing
[ -z "$($H installed | last | jq_py 'print("".join(a["name"] for a in d["ok"]))')" ] || fail plan_is_read_only "plan installed something"

# details_come_from_the_local_catalogue: the words and the release, with no network
fresh
$H refresh >/dev/null
OUT=$($H details flatpak $ID); RC=$?
CHECK=$(echo "$OUT" | last | jq_py 'o=d["ok"]; print(o["entry"]["name"], "|", o["description"][0]["text"], "|", o["releases"][0]["version"], "|", o["license"], "|", o["pictures"])' 2>/dev/null)
WANT="Plutos Fixture | Only used to test the Flathub source. | 1.0 | MIT | 0"
if [ "$RC" = 0 ] && [ "$CHECK" = "$WANT" ]; then ok details_come_from_the_local_catalogue
else fail details_come_from_the_local_catalogue "rc=$RC got=$CHECK out=$OUT"; fi

# install_then_listed_then_uninstall
fresh
$H refresh >/dev/null
OUT=$($H install flatpak $ID); RC=$?
LISTED=$($H installed | last | jq_py 'print(",".join(a["app"]["id"] for a in d["ok"]))')
$H uninstall flatpak $ID >/dev/null; URC=$?
AFTER=$($H installed | last | jq_py 'print(",".join(a["app"]["id"] for a in d["ok"]))')
if [ "$RC" = 0 ] && [ "$LISTED" = "$ID" ] && [ "$URC" = 0 ] && [ -z "$AFTER" ]; then ok install_then_listed_then_uninstall
else fail install_then_listed_then_uninstall "rc=$RC listed=$LISTED urc=$URC after=$AFTER out=$OUT"; fi

# install_of_missing_ref_is_not_found
fresh
$H refresh >/dev/null
OUT=$($H install flatpak org.pikko.Missing); RC=$?
KIND=$(echo "$OUT" | last | jq_py 'print(d["error"]["kind"])' 2>/dev/null)
if [ "$RC" = 1 ] && [ "$KIND" = not_found ]; then ok install_of_missing_ref_is_not_found
else fail install_of_missing_ref_is_not_found "rc=$RC kind=$KIND out=$OUT"; fi

# killed_install_leaves_nothing
# The fixture installs in well under a second, so kill at several moments: a killed run must
# never leave a half-installed app (the list is empty, or the app is complete and removable),
# and at least one kill must land before the install finished, after which a second install works.
HIT=0; BAD=""
for D in 0.01 0.02 0.04 0.08 0.15; do
  fresh
  $H refresh >/dev/null
  timeout -s KILL $D $H install flatpak $ID >/dev/null 2>&1
  LISTED=$($H installed | last | jq_py 'print(",".join(a["app"]["id"] for a in d["ok"]))')
  if [ -z "$LISTED" ]; then
    $H install flatpak $ID >/dev/null && HIT=1 || BAD="second install failed after kill at $D"
  elif [ "$LISTED" = "$ID" ]; then
    $H uninstall flatpak $ID >/dev/null || BAD="partial app after kill at $D"
  else BAD="odd list '$LISTED' after kill at $D"; fi
done
if [ "$HIT" = 1 ] && [ -z "$BAD" ]; then ok killed_install_leaves_nothing
else fail killed_install_leaves_nothing "hit=$HIT bad=$BAD"; fi

# packagekit_source_on_a_real_private_bus: the same tests as the native run, but the fake
# PackageKit claims org.freedesktop.PackageKit on the dbus-daemon started above, so the helper
# takes the real bus path (Hello, name lookup, match rules, ServiceUnknown) end to end.
fresh
if PIKKO_TEST_REAL_BUS=1 packagekit-test --test-threads=1 >/tmp/pk.txt 2>&1; then
  ok "packagekit_source_on_a_real_private_bus ($(grep -c '\.\.\. ok' /tmp/pk.txt) tests)"
else
  fail packagekit_source_on_a_real_private_bus "$(tail -n 25 /tmp/pk.txt)"
fi

# snap_source_tests_in_the_image: the same tests as the native run, here with Linux's own
# unix sockets, and Python from this image serving the recorded snapd fixtures.
fresh
if snap-test --test-threads=1 >/tmp/snap.txt 2>&1; then
  ok "snap_source_tests_in_the_image ($(grep -c '\.\.\. ok' /tmp/snap.txt) tests)"
else
  fail snap_source_tests_in_the_image "$(tail -n 25 /tmp/snap.txt)"
fi

# snap_through_the_real_binary: the helper binary against the fake snapd on a temp socket:
# search answers from snapd, an install polls its change, and with no socket and no network
# Snap is reported unavailable while Flathub still answers.
fresh
SOCK=$W/snapd.sock
python3 /src/core/pikko-appsrc-helper/tests/fake_snapd.py "$SOCK" /src/core/pikko-appsrc-helper/tests/fixtures "$W/snapd.log" done &
FAKE=$!
for _ in $(seq 1 100); do [ -S "$SOCK" ] && break; sleep 0.1; done
OUT=$(PIKKO_SNAPD_SOCKET=$SOCK $H search vlc | last)
GOT=$(echo "$OUT" | jq_py 'print(",".join(a["app"]["id"] for a in d["ok"] if a["app"]["source"]=="snap"))' 2>/dev/null)
PIKKO_SNAPD_SOCKET=$SOCK $H install snap vlc >/dev/null; IRC=$?
LISTED=$(PIKKO_SNAPD_SOCKET=$SOCK $H installed | last | jq_py 'print(",".join(a["app"]["id"] for a in d["ok"] if a["app"]["source"]=="snap"))' 2>/dev/null)
kill $FAKE 2>/dev/null; wait $FAKE 2>/dev/null
$H refresh flatpak >/dev/null
NOSNAP=$(PIKKO_SNAPD_SOCKET=$W/none $H search fixture); NRC=$?
SRC=$(echo "$NOSNAP" | grep '"source":"snap"' | jq_py 'print(d["source_error"]["source"]+":"+d["source_error"]["kind"])' 2>/dev/null)
REST=$(echo "$NOSNAP" | last | jq_py 'print(d["ok"][0]["app"]["id"])' 2>/dev/null)
if [ "$GOT" = "vlc,fancy-editor" ] && [ "$IRC" = 0 ] && [ "$LISTED" = vlc ] && [ "$NRC" = 0 ] \
   && [ "$SRC" = "snap:unavailable" ] && [ "$REST" = "$ID" ]; then ok snap_through_the_real_binary
else fail snap_through_the_real_binary "got=$GOT irc=$IRC listed=$LISTED nrc=$NRC src=$SRC rest=$REST"; fi

# helper_peak_memory_recorded (printed, not gated)
fresh
/usr/bin/time -v $H search fixture >/dev/null 2>/tmp/time.txt
echo "helper_peak_memory: $(grep 'Maximum resident' /tmp/time.txt | sed 's/^[[:space:]]*//')"

if [ "$FAILS" = 0 ]; then echo "APPSRC TEST OK"; exit 0; fi
echo "APPSRC TEST FAILED ($FAILS)"; exit 1
