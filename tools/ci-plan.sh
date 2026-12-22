#!/bin/sh
# What a ci.yml run tests (its changes job): prints code=true|false and
# full=true|false for $GITHUB_OUTPUT.
#   code: the unit jobs run. They gate a merge: pull requests and pushes to
#         main run them only. False for a pull request that changes only
#         documentation, and for the Monday labwc-upstream check.
#   full: every job runs, the desktop, session and package tests on the
#         integration runner too: every push to a release/** or integration-*
#         branch (a release is cut by creating release/X.Y from main).
# Reads GITHUB_EVENT_NAME, GITHUB_REF, GITHUB_SHA and BASE (the pull request's
# base commit).
set -eu
code=true
full=false
case "${GITHUB_EVENT_NAME:-}" in
    pull_request)
        if [ -n "${BASE:-}" ] && git cat-file -e "$BASE^{commit}" 2>/dev/null; then
            if git diff --name-only "$BASE...$GITHUB_SHA" | grep -qvE '\.md$'; then code=true; else code=false; fi
        fi ;;
    push)
        case "${GITHUB_REF:-}" in refs/heads/release/* | refs/heads/integration-*) full=true ;; esac ;;
    schedule)
        code=false ;; # Mondays: only labwc-upstream
esac
echo "code=$code"
echo "full=$full"
