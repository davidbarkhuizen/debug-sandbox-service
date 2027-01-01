# shellcheck shell=bash
# For scripts that run as root in CI: a limit for each of their parts. Tried by limit-test.sh.

# All that the script starts is in this group, and can be ended at once. Stopping the
# script first, to end what is below it, does not work: sudo then stops itself too,
# and nobody continues it.
limited=$(mktemp -d /sys/fs/cgroup/limited-XXXXXX)
echo $$ >"$limited/cgroup.procs"
watch=
# The sleep of the watcher ends after it, or the watcher would go on.
unwatch() {
    # shellcheck disable=SC2046
    if [[ $watch ]]; then kill "$watch" $(pgrep -P "$watch") 2>/dev/null || true; fi
    watch=
}
# say SECONDS WHAT: begins a part, which has so long. One that hangs says what
# ran, and ends the script, with 137. The limit of CI would only end it.
say() {
    local seconds=$1
    shift
    printf '\n== %s (%s)\n' "$*" "$(date +%T)"
    unwatch
    (
        trap - EXIT
        set +e
        sleep "$seconds" >/dev/null 2>&1
        {
            echo "FAILED: not over after $seconds s: $*"
            ps -eo pid,ppid,etimes,stat,wchan:20,args --forest | cut -c1-200 | grep -v '\]$'
            echo "-- what apt and dpkg did last, and whether a download goes on"
            tail -n 15 target/setup /var/log/dpkg.log 2>/dev/null
            ls -l /var/cache/apt/archives/partial /var/lib/apt/lists/partial
            sleep 3
            ls -l /var/cache/apt/archives/partial /var/lib/apt/lists/partial
        } >&2
        # This ends the watcher too.
        echo 1 >"$limited/cgroup.kill"
    ) &
    watch=$!
}
trap unwatch EXIT
