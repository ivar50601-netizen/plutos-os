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

# Updates, against a copy of the fixture repo that newer versions are put into.
OLD_URL=$PIKKO_FLATHUB_URL
REF=app/$ID/$(flatpak --default-arch)/stable
own_repo() {   # a clean installation with version 1, from a repo of its own
  fresh
  cp -r /opt/fixture "$W/fixture" && chmod -R u+w "$W/fixture"
  sed -i "s|file:///opt/fixture|file://$W/fixture|" "$W/fixture/fixture.flatpakrepo"
  export PIKKO_FLATHUB_URL=file://$W/fixture/fixture.flatpakrepo
  $H refresh >/dev/null
  $H install flatpak $ID >/dev/null
}
publish() {   # publish <name> [grant]: a newer version, which may also have this in [Context]
  { ostree --repo="$W/fixture/repo" checkout -U "$REF" "$W/$1" \
    && { [ -z "${2:-}" ] || sed -i "s|^\[Context\]\$|[Context]\n$2|" "$W/$1/metadata"; } \
    && head -c 90000 /dev/urandom > "$W/$1/files/share/more.bin" \
    && flatpak build-export --disable-sandbox "$W/fixture/repo" "$W/$1" stable \
    && flatpak build-update-repo "$W/fixture/repo"; } >"$W/$1.txt" 2>&1 || cat "$W/$1.txt" >&2
}
newest() { ostree --repo="$W/fixture/repo" rev-parse "$REF"; }
here() { flatpak info --user --show-commit $ID; }
kind() { last | jq_py 'print(d["error"]["kind"])' 2>/dev/null; }
pin() { $H plan-update flatpak $ID | last | jq_py 'print(d["ok"]["pin"])' 2>/dev/null; }
gains() { $H plan-update flatpak $ID | last | jq_py 'print("; ".join(p["words"] for p in d["ok"]["permissions"]))' 2>/dev/null; }
count() { $H updates | last | jq_py 'print(len(d["ok"]))' 2>/dev/null; }

# update_finds_plans_and_gets_the_newer_version
own_repo
NONE=$(count)
CURRENT=$($H plan-update flatpak $ID | kind)
publish v2 'devices=all;'
FOUND=$(count); GAINS=$(gains); PIN=$(pin); V2=$(newest)
$H update flatpak $ID "$PIN" >"$W/update.txt"; URC=$?
AFTER=$(count)
if [ "$NONE" = 0 ] && [ "$CURRENT" = up_to_date ] && [ "$FOUND" = 1 ] && [ "$URC" = 0 ] && [ "$AFTER" = 0 ] \
   && [ "$GAINS" = "Can use your camera, microphone and other devices" ] && [ "$(here)" = "$V2" ]; then
  ok update_finds_plans_and_gets_the_newer_version
else
  fail update_finds_plans_and_gets_the_newer_version "none=$NONE current=$CURRENT found=$FOUND gains=$GAINS pin=$PIN urc=$URC after=$AFTER here=$(here) v2=$V2 update=$(cat "$W/update.txt")"
fi

# update_installs_only_the_version_asked_about: another is published between the question and
# the yes, once with the same rights and once with more
for GRANT in '' 'devices=all;'; do
  own_repo
  publish v2
  PIN=$(pin); V2=$(newest)
  publish v3 "$GRANT"
  V3=$(newest)
  $H update flatpak $ID "$PIN" >"$W/update.txt"; URC=$?
  NOW=$(here); LEFT=$(count); GAINS=$(gains)
  WANT=''; [ -z "$GRANT" ] || WANT='Can use your camera, microphone and other devices'
  if [ "$URC" = 0 ] && [ "$V2" != "$V3" ] && [ "$NOW" = "$V2" ] && [ "$LEFT" = 1 ] && [ "$GAINS" = "$WANT" ]; then
    ok "update_installs_only_the_version_asked_about (${GRANT:-same rights})"
  else
    fail update_installs_only_the_version_asked_about "grant=$GRANT urc=$URC now=$NOW v2=$V2 v3=$V3 left=$LEFT gains=$GAINS update=$(cat "$W/update.txt")"
  fi
done

# update_installs_nothing_when_what_was_asked_about_is_gone_or_differs
own_repo
V1=$(here)
publish v2 'devices=all;'
PIN=$(pin); V2=$(newest)
# The rights shown were others than the version's own.
WRONG=${PIN%-*}-$(printf '0%.0s' $(seq 64))
K1=$($H update flatpak $ID "$WRONG" | kind); H1=$(here)
# It was asked about another version than the one here.
WRONG=$V2-${PIN#*-}
K2=$($H update flatpak $ID "$WRONG" | kind); H2=$(here)
# The version is taken out of the repo.
publish v3
ostree --repo="$W/fixture/repo" prune --delete-commit="$V2" >"$W/prune.txt" 2>&1
K3=$($H update flatpak $ID "$PIN" | kind); H3=$(here)
if [ "$K1/$K2/$K3" = changed/changed/changed ] && [ "$H1" = "$V1" ] && [ "$H2" = "$V1" ] && [ "$H3" = "$V1" ]; then
  ok update_installs_nothing_when_what_was_asked_about_is_gone_or_differs
else
  fail update_installs_nothing_when_what_was_asked_about_is_gone_or_differs "kinds=$K1/$K2/$K3 here=$H1/$H2/$H3 v1=$V1 v2=$V2 prune=$(cat "$W/prune.txt")"
fi
# what_comes_with_an_update_gives_the_app_nothing: the new version needs a runtime and has an
# extension, and both ask for everything in their own metadata. The question names nothing new,
# and when Flatpak starts the app it has only the app's own rights. What Flatpak would give it is
# read where Flatpak hands it over: a stand-in for bwrap (the sandbox can't be made in this
# container) keeps its arguments and the app's rights as Flatpak worked them out.
own_repo
A=$(flatpak --default-arch)
R=$W/fixture/repo
part() {   # part <id> <branch> <more metadata>: a runtime or extension that asks for everything
  mkdir -p "$W/$1/usr/bin" "$W/$1/files/bin" "$W/$1/export"
  echo x > "$W/$1/usr/part"; echo x > "$W/$1/files/part"
  printf '%s\n' '[Runtime]' "name=$1" "$3" '[Context]' 'shared=network;ipc;' 'devices=all;' \
    'sockets=x11;pulseaudio;session-bus;system-bus;' 'filesystems=host;' 'features=devel;' \
    '[Session Bus Policy]' 'org.freedesktop.Flatpak=talk' \
    '[Environment]' "FROM_${1##*.}=yes" > "$W/$1/metadata"
  flatpak build-export --disable-sandbox --runtime "$R" "$W/$1" "$2"
}
{ part org.pikko.Platform 1 "runtime=org.pikko.Platform/$A/1
sdk=org.pikko.Platform/$A/1"
  part $ID.Extra stable "[ExtensionOf]
ref=$REF"
  ostree --repo="$R" checkout -U "$REF" "$W/v2" \
    && sed -i -e "s|^runtime=.*|runtime=org.pikko.Platform/$A/1|" -e '/^sdk=/d' "$W/v2/metadata" \
    && printf '\n[Extension %s]\ndirectory=extra\nversion=stable\n' "$ID.Extra" >> "$W/v2/metadata" \
    && mkdir -p "$W/v2/files/extra" \
    && flatpak build-export --disable-sandbox "$R" "$W/v2" stable \
    && flatpak build-update-repo "$R"; } >"$W/parts.txt" 2>&1
export PIKKO_FLATPAK_PARTS=1
GAINS=$(gains); PIN=$(pin); V2=$(newest)
$H update flatpak $ID "$PIN" >"$W/update.txt" 2>&1; URC=$?
unset PIKKO_FLATPAK_PARTS
CAME=$(flatpak list --user --runtime --columns=application 2>/dev/null | sort | tr '\n' ' ')
cat > "$W/bwrap" <<PY
#!/usr/bin/python3
import glob, json, os, sys
a, i = [], 1
while i < len(sys.argv):
    if sys.argv[i] == "--args":
        with os.fdopen(int(sys.argv[i + 1]), "rb") as f:
            a += [x.decode() for x in f.read().split(b"\0")]
        i += 2
    else:
        a.append(sys.argv[i]); i += 1
if any(x.endswith("ldconfig") for x in a):
    # Flatpak first has a cache of libraries made; an empty one will do.
    out = a[a.index("-C") + 1]
    for k, x in enumerate(a):
        if x == "--bind" and out.startswith(a[k + 2] + "/"):
            open(a[k + 1] + out[len(a[k + 2]):], "w").close()
else:
    info = [open(p).read() for p in glob.glob("$W/run/.flatpak/*/info")]
    json.dump({"args": a, "info": info}, open("$W/start.json", "w"))
PY
chmod +x "$W/bwrap"
env -u DBUS_SESSION_BUS_ADDRESS FLATPAK_BWRAP="$W/bwrap" flatpak run --user $ID >"$W/run.txt" 2>&1
RIGHTS=$(python3 - "$W/start.json" 2>&1 <<'PY'
import configparser, json, sys
d = json.load(open(sys.argv[1]))
a = d["args"]
assert len(d["info"]) == 1, "one start"
c = configparser.RawConfigParser(delimiters=("=",), strict=False); c.optionxform = str
c.read_string(d["info"][0])
got = {k: sorted(filter(None, v.split(";"))) for k, v in c["Context"].items()}
assert got == {"shared": ["network"], "sockets": ["x11"], "filesystems": ["home"]}, got
assert not [s for s in c.sections() if "Policy" in s], c.sections()
pairs = list(zip(a, a[1:], a[2:]))
assert ("--dev-bind", "/dev", "/dev") not in pairs, "all devices"
assert "--unshare-ipc" in a, "ipc"
# The runtime's settings are there, so its metadata was read and only its rights were dropped.
assert ("--setenv", "FROM_Platform", "yes") in pairs, "the runtime's metadata wasn't used"
print("the app's own")
PY
)
if [ "$URC" = 0 ] && [ -n "$PIN" ] && [ -z "$GAINS" ] && [ "$(here)" = "$V2" ] \
   && [ "$CAME" = "$ID.Extra org.pikko.Platform " ] && [ "$RIGHTS" = "the app's own" ]; then
  ok what_comes_with_an_update_gives_the_app_nothing
else
  fail what_comes_with_an_update_gives_the_app_nothing "urc=$URC pin=$PIN gains=$GAINS here=$(here) v2=$V2 came=$CAME rights=$RIGHTS update=$(cat "$W/update.txt") run=$(cat "$W/run.txt") parts=$(cat "$W/parts.txt")"
fi
export PIKKO_FLATHUB_URL=$OLD_URL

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
