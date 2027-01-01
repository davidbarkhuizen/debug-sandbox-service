#!/bin/bash
# Says whether this machine is ready for debug-sandbox-service. Changes nothing.

# Commands in single quotes are run later, by eval in check().
# shellcheck disable=SC2016
set -uo pipefail
export LC_ALL=C.UTF-8 PATH=/usr/sbin:/usr/bin:/sbin:/bin

SERVICE=debug-sandbox
CLIENT=sandbox-client
failed=0

[[ $(id -u) == 0 ]] || {
    echo "check: run it with sudo" >&2
    exit 2
}

ok() { printf 'ok       %s\n' "$*"; }
note() { printf 'note     %s\n' "$*"; }
bad() {
    printf 'WRONG    %s\n' "$*"
    failed=1
}
# check WHAT COMMAND…: whether the command succeeds.
check() {
    local what=$1
    shift
    if "$@" >/dev/null 2>&1; then ok "$what"; else bad "$what"; fi
}
as() {
    local name=$1
    shift
    setpriv --reuid "$name" --regid "$name" --clear-groups --no-new-privs env -i PATH=/usr/bin:/bin "$@"
}

# shellcheck source=/dev/null
check "Ubuntu 26.04 on x86-64" eval '. /etc/os-release; [[ $ID$VERSION_ID$(uname -m) == ubuntu26.04x86_64 ]]'
for program in bwrap as ld cc gdb strace nasm objdump nft sshd; do
    check "$program is installed" command -v "$program"
done

# The likeliest way out of the sandbox is a mistake in Linux. Only from what apt and dpkg know
# already. These are notes, as the service works, and a setup ends with one that waits for a restart.
old=
while read -r status package installed; do
    [[ $status == ii ]] || continue
    offered=$(apt-cache policy "$package" | awk '$1 == "Candidate:" {print $2}')
    if dpkg --compare-versions "${offered:-0}" gt "$installed" 2>/dev/null; then
        note "a newer Linux is offered and not installed: $package $offered. Run setup/setup.sh again"
        old=1
    fi
done < <(dpkg-query -W -f '${db:Status-Abbrev} ${Package} ${Version}\n' 'linux-image-*' 2>/dev/null)
# Others of the same kind, such as generic: the kinds cannot be compared.
running=$(uname -r)
newest=$(dpkg-query -W -f '${db:Status-Abbrev} ${Package}\n' "linux-image-[0-9]*-${running##*-}" 2>/dev/null |
    sed -n 's/^ii *linux-image-//p' | sort -V | tail -1)
if [[ $newest && $newest != "$running" &&
    $(printf '%s\n' "$newest" "$running" | sort -V | tail -1) == "$newest" ]]; then
    note "Linux $running runs, and the newer $newest is installed. Restart this machine"
    old=1
fi

memory=$(awk '$1 == "MemTotal:" {print int($2 / 1000)}' /proc/meminfo)
if ((memory < 7000)) || (($(nproc) < 4)); then
    note "$memory MB of memory and $(nproc) processors. Advised: 8 GB and 4"
fi

controllers=" $(cat /sys/fs/cgroup/cgroup.controllers 2>/dev/null) "
for one in cpu memory pids; do
    check "control groups can limit $one" test "${controllers/ $one /}" != "$controllers"
done
check "programs are debugged only by who started them" test "$(sysctl -n kernel.yama.ptrace_scope)" -ge 1
pattern=$(sysctl -n kernel.core_pattern)
check "no program is started for a crash" test "${pattern:0:1}" != "|"

for name in "$SERVICE" "$CLIENT"; do
    if ! getent passwd "$name" >/dev/null; then
        bad "the account $name is there"
        continue
    fi
    ok "the account $name is there"
    check "$name has no password" eval '[[ $(passwd --status '"$name"') == *" L "* ]]'
    check "$name is in no other group" test "$(id -Gn "$name")" = "$name"
    # sudo also succeeds here if it only says that there is nothing.
    check "$name may not use sudo" eval '[[ $(sudo -n -l -U '"$name"' 2>&1) == *"not allowed"* ]]'
done

if getent passwd "$SERVICE" >/dev/null; then
    box=(bwrap --unshare-all --unshare-user --disable-userns --die-with-parent --new-session
        --clearenv --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib
        --symlink usr/lib64 /lib64 --proc /proc --dev /dev --tmpfs /tmp)
    check "$SERVICE can start a sandbox" as "$SERVICE" "${box[@]}" /usr/bin/true
    # With a layer in memory over its files, as the service runs Python.
    box+=(--overlay-src /usr/share/doc --tmp-overlay /work --chdir /work)
    check "Python works in it" as "$SERVICE" "${box[@]}" /usr/bin/python3 -B -c \
        'import ctypes, multiprocessing, sqlite3, ssl; open("new", "w").write("x")'
    for package in pytest pyflakes; do
        check "Python has $package" as "$SERVICE" /usr/bin/python3 -I -c "import $package"
    done
    check "a debugger works in it" eval '[[ $(as "$SERVICE" "${box[@]}" /usr/bin/gdb -nx --batch \
        -ex starti -ex "info registers rip" /usr/bin/true 2>&1) == *rip*0x* ]]'
fi

if nft list table inet debug_sandbox >/dev/null 2>&1; then
    ok "the firewall is on"
    check "it is on after a restart too" systemctl is-enabled debug-sandbox-firewall.service
    check "nothing comes in that is not named" eval \
        '[[ $(nft list chain inet debug_sandbox in) == *"policy drop"* ]]'
    count() { nft -j list counter inet debug_sandbox "$1" | python3 -I -c \
        'import json,sys; print(next(o["counter"]["packets"] for o in json.load(sys.stdin)["nftables"] if "counter" in o))'; }
    # 192.0.2.1 is for examples and belongs to nobody. 127.0.0.53 is this machine's name server.
    for pair in "$SERVICE service_out" "$CLIENT client_out"; do
        read -r name counter <<<"$pair"
        getent passwd "$name" >/dev/null || continue
        for to in 192.0.2.1/443 127.0.0.53/53; do
            before=$(count "$counter")
            as "$name" timeout 3 bash -c "exec 3<>/dev/tcp/$to" >/dev/null 2>&1
            check "$name cannot reach ${to%/*}" test "$(count "$counter")" -gt "${before:-0}"
        done
    done
else
    bad "the firewall is on"
fi
if [[ $(sshd -T 2>/dev/null) == *'passwordauthentication yes'* ]]; then
    note "SSH takes passwords. With a key on this machine, turn that off: see docs/setup.md"
fi
if [[ -e /run/reboot-required ]]; then note "updates wait for a restart"; fi

if ((failed)); then
    echo "This machine is NOT ready."
elif [[ $old ]]; then
    echo "This machine is ready, but its Linux is old: see the notes above."
else
    echo "This machine is ready."
fi
exit "$failed"
