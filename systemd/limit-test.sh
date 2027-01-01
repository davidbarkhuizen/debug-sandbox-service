#!/bin/bash
# Tries the limit of systemd/limit.sh, under sudo as in CI. ONLY for a machine that is thrown away.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")/.."
[[ ${CI:-} == true && $(id -u) == 0 ]] || {
    echo "test: only in CI, with sudo" >&2
    exit 2
}

output=$(mktemp)
fail() {
    echo "FAILED: $*" >&2
    cat "$output" >&2
    ps -eo pid,ppid,stat,args --forest | cut -c1-200 | tail -n 40 >&2
    exit 1
}
# run COMMANDS: how they end is in code. Nothing stands still for longer than 20 s.
run() {
    code=0
    {
        timeout --kill-after=1 20 sudo CI=true bash -euo pipefail -c ". systemd/limit.sh; $1" \
            >"$output" 2>&1 || code=$?
    } 2>/dev/null
}
# All that runs in the parts below has this number.
left() { pgrep -fa 98765 >&2; }

# A grandchild at the front of a pipe, in a session of its own, that ignores SIGTERM.
SECONDS=0
run 'say 1 "It hangs"
    bash -c "trap \"\" TERM; setsid --wait sleep 98765; true" | cat'
[[ $code == 137 ]] || fail "it ended with $code"
((SECONDS < 15)) || fail "the limit ended nothing for $SECONDS s"
if left; then fail "this is left"; fi
grep -qF 'FAILED: not over after 1 s: It hangs' "$output" || fail "it does not say what hung"
grep -q 'sleep 98765' "$output" || fail "it does not say what ran"

# The first part ends in time, and the second goes on for longer than the first could.
run 'say 2 "In time"; true; say 98765 "Another"; sleep 3; echo over'
[[ $code == 0 && $(tail -n 1 "$output") == over ]] || fail "it ended with $code"
if grep FAILED "$output"; then fail "the limit came for a part that was over"; fi
if left; then fail "this is left"; fi
echo "The limit ends what hangs, and only that."
