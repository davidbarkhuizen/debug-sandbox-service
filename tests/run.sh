#!/bin/bash
# Runs the tests in a unit of their own, as the service will run: systemd hands
# them a control group. Without one, no sandbox starts, and the tests skip that.
# Arguments go to cargo test.
set -euo pipefail
cd "$(dirname "$0")/.."

unit=(--wait --pipe --collect --quiet --working-directory="$PWD"
    --setenv=NEEDS_GROUPS=1 --setenv=PATH="$PATH" --setenv=HOME="$HOME"
    --property=Delegate=yes --property=DelegateSubgroup=tests
    # Against a test that goes wrong.
    --property=MemoryMax=1500M
    --property=TasksMax=600 --property=RuntimeMaxSec=600)
if [[ -n ${CI:-} ]]; then
    # Nobody is logged in there, so the unit is one of the system.
    exec sudo systemd-run "${unit[@]}" --setenv=CI="$CI" --setenv=CARGO_INCREMENTAL=0 \
        --uid="$(id -u)" --gid="$(id -g)" "$(command -v cargo)" test "$@"
fi
exec systemd-run --user "${unit[@]}" --property=MemorySwapMax=0 "$(command -v cargo)" test "$@"
