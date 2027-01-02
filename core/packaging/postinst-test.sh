#!/bin/sh
# Tests debian/postinst and prerm with a stand-in systemctl.
# Run: sh core/packaging/postinst-test.sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() { echo "FAIL: $*"; exit 1; }

mkdir "$work/bin"

# dpkg only compares versions here. Use the real one when there is one (CI),
# else a stand-in that sorts plain versions.
if ! command -v dpkg >/dev/null 2>&1; then
    cat > "$work/bin/dpkg" <<'STUB'
#!/bin/sh
[ "$1" = "--compare-versions" ] && [ "$3" = "lt" ] || exit 2
[ "$2" != "$4" ] && [ "$(printf '%s\n%s\n' "$2" "$4" | sort -V | head -1)" = "$2" ]
STUB
    chmod +x "$work/bin/dpkg"
fi
# The enabled state the stand-in reports for is-enabled.
cat > "$work/bin/systemctl" <<STUB
#!/bin/sh
echo "\$*" >> "$work/calls"
case "\$*" in
*is-enabled*) [ -e "$work/enabled" ] ;;
esac
STUB
chmod +x "$work/bin/systemctl"

# The scripts run as root, so they take no path from the environment. The test
# runs copies of them with /var/lib/pikko changed to a folder of its own.
state="$work/state"
mkdir "$work/debian"
for s in preinst postinst prerm postrm; do
    sed "s|\"/var/lib/pikko|\"$state|g" "$here/debian/$s" > "$work/debian/$s"
    grep -q "\"$state" "$work/debian/$s" || fail "$s does not use the state folder"
    ! grep -q '/var/lib/pikko' "$work/debian/$s" || fail "$s still names the real state folder"
done
run() {
    script=$1
    shift
    : > "$work/calls"
    PATH="$work/bin:$PATH" sh "$work/debian/$script" "$@" >/dev/null
}
enabled() { grep -q -- "--global enable pikko-agentd.service" "$work/calls"; }

# 1. A first install turns the assistant on for everyone.
run postinst configure
enabled || fail "a first install did not enable the service"

# 2. An upgrade (or reinstall) keeps the choice the administrator made.
run postinst configure 0.4.3
[ ! -s "$work/calls" ] || fail "an upgrade touched the service: $(cat "$work/calls")"

# 3. Other maintainer-script steps do nothing.
run postinst abort-upgrade 0.4.3
[ ! -s "$work/calls" ] || fail "abort-upgrade touched the service"

# 4. An upgrade's prerm leaves the service alone.
run prerm upgrade 0.4.3
[ ! -s "$work/calls" ] || fail "an upgrade's prerm touched the service"

# 5. Remove, then install again: the config files stay, so the install has a
# previous version, but the disable was the package's own: turn it back on.
: > "$work/enabled"
run prerm remove
grep -q -- "--global disable pikko-agentd.service" "$work/calls" || fail "remove did not disable the service"
run postinst configure 0.4.2
enabled || fail "installing again after a remove left the assistant off"
[ ! -e "$state/disabled-by-package" ] || fail "the marker was not cleared"
# ...and the next upgrade is left alone again.
run postinst configure 0.4.3
[ ! -s "$work/calls" ] || fail "the upgrade after a reinstall touched the service"

# 6. An administrator who turned it off keeps it off through remove and install.
rm -f "$work/enabled"
run prerm remove
[ ! -e "$state/disabled-by-package" ] || fail "remove marked a service the administrator had turned off"
run postinst configure 0.4.2
[ ! -s "$work/calls" ] || fail "an install turned back on what the administrator turned off"

# 7. An upgrade from 0.4.1 (preinst upgrade) leaves what the administrator
# chose: nothing is marked, so postinst leaves the service alone.
rm -f "$work/enabled"
run preinst upgrade 0.4.1
[ ! -e "$state/disabled-by-package" ] || fail "an upgrade was marked"
run postinst configure 0.4.1
[ ! -s "$work/calls" ] || fail "an upgrade from 0.4.1 turned back on what the administrator turned off"

# 8. Removed by an older version (no marker), then installed: preinst sees
# "install <old>" and marks it, so the assistant comes back on.
run preinst install 0.4.1
[ -e "$state/disabled-by-package" ] || fail "an older version's remove was not marked"
run postinst configure 0.4.1
enabled || fail "installing over a package an older version removed left the assistant off"
# A first install, and a reinstall after a remove by this version, are not marked here.
run preinst install
[ ! -e "$state/disabled-by-package" ] || fail "a first install was marked"
run preinst install 0.4.2
[ ! -e "$state/disabled-by-package" ] || fail "a reinstall after this version's remove was marked"

# 9. Purge clears the marker.
mkdir -p "$state" && : > "$state/disabled-by-package"
run postrm purge
[ ! -e "$state/disabled-by-package" ] || fail "purge left the marker"
echo "ok"
