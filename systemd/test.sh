#!/bin/bash
# Tries both units. ONLY for a machine that is thrown away afterwards, as in CI.
# First, as an ordinary user and where all can read:
#   cargo test --no-run --color never 2>&1 | tee target/built
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")/.."
[[ ${CI:-} == true && $(id -u) == 0 && -n ${SUDO_USER:-} ]] || {
    echo "test: only in CI, with sudo" >&2
    exit 2
}

NAME=debug-sandbox-service
GROUP=/sys/fs/cgroup/system.slice/$NAME.service
CACHE=/var/cache/$NAME
CLIENTS=/run/$NAME/service.json
# shellcheck source=systemd/limit.sh
. systemd/limit.sh
server=
access=
trap 'unwatch; kill $server $access 2>/dev/null || true' EXIT
fail() {
    echo "FAILED: $*" >&2
    journalctl -u "$NAME" -n 60 -o cat --no-pager >&2 || true
    journalctl --user-unit "$NAME" -n 30 -o cat --no-pager >&2 || true
    exit 1
}
soon() {
    local what=$1
    shift
    for _ in {1..200}; do
        if "$@"; then return; fi
        sleep 0.1
    done
    fail "not soon: $what"
}
# The path of a program with tests, by what cargo said.
tests() { sed -n "s|.*Executable tests/$1.rs (\(.*\))|\1|p" target/built; }
# The rules of the common interface, against a service that runs.
# interface FILE_FOR_CLIENTS COMMAND…: the command makes it run as the client.
interface() { "${@:2}" env "TOOL_SERVER=$1" "$(tests interface)" 2>&1 | grep -E '^test |panicked'; }
client() { setpriv --reuid sandbox-client --regid sandbox-client --clear-groups "$@"; }

say 240 "The machine"
# The server of this source sometimes refuses a download, and nothing here needs it.
{ grep -rl packages.microsoft.com /etc/apt/sources.list.d || true; } | xargs -r rm -v
apt-get -qq -y purge 'php*' firefox google-chrome-stable microsoft-edge-stable azure-cli \
    >/dev/null || apt-get -qq -y purge 'php*' >/dev/null
# A new Linux is some 200 MB, and is not started here. setup/test.sh tries that one is installed.
# Not by apt-mark hold, as check.sh would still say that a newer one is offered.
linux() {
    dpkg-query -W -f '${source:Package} ${Package} ${Version}\n' | awk '$1 ~ /^linux/ && NF == 3 {
        print "Package: " $2 "\nPin: version " $3 "\nPin-Priority: 1000\n" }'
}
linux >/etc/apt/preferences.d/linux
# Its parts are shown, with the time of each.
setup/setup.sh --clients 10.99.0.2 --yes | tee target/setup | grep --line-buffered '^== ' |
    while read -r part; do echo "$(date +%T) $part"; done
linux | cmp - /etc/apt/preferences.d/linux || fail "another Linux was installed"
if grep 'newer Linux is offered' target/setup; then fail "the check asks for another Linux"; fi

say 90 "Installing, as docs/units.md says"
install -m 755 target/debug/$NAME /usr/local/bin/
install -m 644 systemd/$NAME.service systemd/$NAME.socket /etc/systemd/system/
systemctl daemon-reload
systemd-analyze verify $NAME.service $NAME.socket
systemctl enable --now $NAME.socket $NAME.service
ready() { [[ -d $GROUP/work && -n $(ls -A "$CACHE" 2>/dev/null) && -e $CLIENTS ]]; }
soon "the service runs" ready
[[ $(stat -c '%U %a' "$CACHE") == "debug-sandbox 700" ]] || fail "its folder"
[[ $(<"$GROUP/work/memory.swap.max") == 0 && $(<"$GROUP/service/cpu.weight") == 1000 ]] || fail "groups"
[[ $(stat -c '%U %G %a' "$CLIENTS") == "debug-sandbox sandbox-client 640" ]] || fail "the file for clients"

say 90 "The clients find the service, and nobody else does"
interface "$CLIENTS" client || fail "the interface"
if setpriv --reuid nobody --regid nogroup --clear-groups cat "$CLIENTS"; then
    fail "others can read the secret"
fi
if client bash -c ": >>$CLIENTS" 2>/dev/null; then fail "clients can change the file"; fi
journalctl --sync
journalctl -u $NAME -o cat --no-pager | grep '^refused: ' || fail "the log"
[[ $(journalctl -u $NAME -o cat --no-pager | grep -c '^refused: ') -lt 4 ]] || fail "too much in the log"
secret=$(grep -oE '[0-9a-f]{64}' "$CLIENTS")
if journalctl --no-pager | grep -qF "$secret"; then fail "the secret is in the journal"; fi

systemctl stop $NAME.service
[[ $(systemctl show -P Result $NAME.service) == success && -z $(ls -A "$CACHE") && ! -e $GROUP &&
    ! -e $CLIENTS ]] || fail "something is left"

say 90 "access tells the clients of each new secret"
setpriv --reuid sandbox-client --regid sandbox-client --clear-groups \
    /usr/local/bin/$NAME access >target/lines &
access=$!
says() { [[ $(tail -n 1 target/lines) == "$1" ]]; }
# Read once, as the file can go at any moment.
another_secret() {
    local content
    content=$(cat "$CLIENTS" 2>/dev/null) || return
    [[ $content != *"$secret"* ]] && says "{\"service\":$content}"
}
soon "there is no service" says '{"service":null}'
systemctl start $NAME.service
soon "the new secret" another_secret
secret=$(grep -oE '[0-9a-f]{64}' "$CLIENTS")
systemctl kill --kill-whom=main --signal=KILL $NAME.service
soon "the secret after that" another_secret
if setpriv --reuid nobody --regid nogroup --clear-groups /usr/local/bin/$NAME access |
    head -n 1 | tee target/refused | grep -F '"secret"'; then
    fail "access gives others the secret"
fi
grep -F 'Permission denied' target/refused || fail "access does not say what is wrong"
systemctl stop $NAME.service
soon "the service is gone" says '{"service":null}'
[[ $(grep -oE '[0-9a-f]{64}' target/lines | sort -u | wc -l) == 2 &&
    $(grep -c '"secret"' target/lines) == 2 ]] || fail "an old secret came back"
kill "$access"
access=
# Or systemd refuses a start after five others within 10 seconds.
systemctl reset-failed $NAME.service

# instead FOLDER_OF_UNITS LINE…: other lines for the unit. All else stays as it is.
instead() {
    mkdir -p "$1/$NAME.service.d"
    printf '%s\n' "[Service]" "ExecStart=" "${@:2}" >"$1/$NAME.service.d/test.conf"
}

say 90 "The firewall is needed"
systemctl start $NAME.service
systemctl stop debug-sandbox-firewall.service
is_off() { ! systemctl is-active --quiet $NAME.service; }
soon "it stops with the firewall" is_off
mv /etc/debug-sandbox/firewall.nft /etc/debug-sandbox/away
if systemctl start $NAME.service; then fail "it runs without the firewall"; fi
mv /etc/debug-sandbox/away /etc/debug-sandbox/firewall.nft
systemctl reset-failed
systemctl start debug-sandbox-firewall.service

say 300 "The tests, in the unit of the system"
# They make a hostile program there.
mkdir -p target/tmp
chown -R debug-sandbox target/tmp
# The account has no home. Some tests look for its name in the sandbox.
install -d -o debug-sandbox "$CACHE/somebody"
for one in limits sandbox starter refused output ending run_python check_python run_pytest; do
    # Left out is what first has to work outside the sandbox, and cannot in this unit:
    # the internet (PrivateNetwork), /home (ProtectHome), rare sockets, and sudo.
    instead /etc/systemd/system "ExecStart=$PWD/$(tests $one) --show-output \
        --skip there_is_no_way_to_the_internet \
        --skip files_of_the_user_are_not_there \
        --skip only_three_kinds_of_sockets_can_be_made --skip a_crash_starts_no_handler" \
        Type=oneshot Restart=no TimeoutStartSec=120 "ReadWritePaths=$PWD/target/tmp" \
        "Environment=CI=true FLOODS=1 NEEDS_GROUPS=1 HOME=$CACHE/somebody CARGO_MANIFEST_DIR=$PWD"
    systemctl daemon-reload
    # Or systemd refuses a start after five others within 10 seconds.
    systemctl reset-failed $NAME.service
    since=$(date +%s.%N)
    if systemctl start $NAME.service; then good=1; else good=; fi
    journalctl --sync
    journalctl -u $NAME --since "@$since" -o cat --no-pager | grep -E '^test |panicked|SKIPPED' || true
    [[ $good ]] || fail "$one"
done
rmdir "$CACHE/somebody"

say 90 "Ways out of the unit"
# An address of the internet, which others here do reach.
internet=$(getent ahostsv4 github.com | awk 'NR == 1 {print $1}')
python3 -m http.server 8000 --bind 127.0.0.1 >/dev/null 2>&1 &
server=$!
soon "the port is open" eval '(exec 3<>/dev/tcp/127.0.0.1/8000) 2>/dev/null'
cp /proc/net/unix target/sockets
outside() {
    setpriv --reuid debug-sandbox --regid debug-sandbox --clear-groups \
        python3 -I systemd/ways-out.py "$internet" target/sockets
}
inside() {
    instead /etc/systemd/system \
        "ExecStart=/usr/bin/python3 -I $PWD/systemd/ways-out.py $internet $PWD/target/sockets" \
        Type=oneshot Restart=no TimeoutStartSec=60 "StandardOutput=truncate:/var/log/ways-out"
    systemctl daemon-reload
    # Or systemd refuses a start after five others.
    systemctl reset-failed $NAME.service
    systemctl start $NAME.service || fail "ways out"
    cat /var/log/ways-out
}
# Something in each of these folders that others could see.
touch /tmp/of-others /var/tmp/of-others /dev/shm/of-others
echo "-- outside, with the firewall"
outside | tee /tmp/outside
for open in 'socket @' 'socket /run/dbus/system_bus_socket' 'ciphers of Linux' 'write /opt' \
    'write /dev/shm' 'socket /run/systemd/resolve/io.systemd.Resolve'; do
    grep -q "^OPEN   $open" /tmp/outside || fail "this shows nothing: $open"
done
if grep -E '^see .*: (no|0)$|CapBnd: 0000000000000000|NoNewPrivs: 1' /tmp/outside; then
    fail "this shows nothing"
fi
echo "-- in the unit, with the firewall"
# Says what is open, but for what has to be.
open_in() {
    grep '^OPEN' "$1" | grep -vxE \
        'OPEN   write (/tmp|/var/tmp|/(run|var/cache)/debug-sandbox-service)' || true
    grep '^see ' "$1" | grep -vE ': (no|0)$' || true
    grep '^space' "$1" | grep -xFf - /tmp/outside || true
    grep -qx 'status NoNewPrivs: 1' "$1" || echo "new privileges"
    grep -qx 'status CapBnd: 0000000000000000' "$1" || echo "capabilities"
}
inside | tee /tmp/inside
[[ $(grep -c 'socket' /tmp/inside) == $(grep -c 'socket' /tmp/outside) ]] || fail "not all were tried"
[[ -z $(open_in /tmp/inside) ]] || fail "a way out: $(open_in /tmp/inside)"
echo "-- without the rules of the firewall, outside and in the unit"
# The unit of the firewall goes on, as it only loads the rules.
nft delete table inet debug_sandbox
outside | grep -E 'name server|port|internet' | tee /tmp/outside-open
[[ $(grep -c '^OPEN' /tmp/outside-open) == 4 ]] || fail "this shows nothing"
inside >/tmp/inside
[[ -z $(open_in /tmp/inside) ]] || fail "a way out: $(open_in /tmp/inside)"
systemctl restart debug-sandbox-firewall.service

say 90 "A connection starts the service"
rm /etc/systemd/system/$NAME.service.d/test.conf
systemctl daemon-reload
is_off || fail "it runs already"
[[ $(client curl -s --max-time 10 -o /dev/null -w '%{http_code}' http://127.0.0.1:7391/v1/info) == 401 ]] ||
    fail "no answer"
soon "the service runs" ready
client bash -c "secret=\$(grep -oE '[0-9a-f]{64}' $CLIENTS)
    curl -sf --max-time 10 -H \"Authorization: Bearer \$secret\" http://127.0.0.1:7391/v1/info" |
    tee target/info | grep -F '"name":"debug-sandbox-service"' || fail "another answer"
# It has tried a sandbox in this unit, and looked at what setup.sh has set.
grep -qF '"problems":[]' target/info || fail "problems"

say 90 "A Python program fails, is checked, repaired and tested, and runs"
address=http://127.0.0.1:7391/v1
secret=$(grep -oE '[0-9a-f]{64}' "$CLIENTS")
context=$(printf '%032x' 1)
requests=0
# The secret is for this machine alone, which is thrown away.
ask() { client curl -s --max-time 60 -H "Authorization: Bearer $secret" "$@"; }
call() {
    requests=$((requests + 1))
    ask -d "{\"context\":\"$context\",\"request_id\":\"$(printf '%032x' $requests)\",\"arguments\":$2}" \
        "$address/tools/$1" | tee target/answer
}
ask -X PUT "$address/contexts/$context"
file() { printf '{"path":"%s","base64":"%s"}' "$1" "$(base64 -w0)"; }
cart=$(file src/shop/cart.py <<'EOF'
def mean(xs):
    return sum(xs[i] for i in range(len(xs) + 1)) / len(xs)
EOF
)
tests=$(file tests/test_cart.py <<'EOF'
from shop.cart import mean

def test_mean():
    assert mean([1, 2, 6]) == 3
EOF
)
call put_python_files "{\"files\":[$cart,$tests]}"
call write_python_file '{"path":"main.py","source_code":"from shop.cart import mean\nprint(mean([1, 2, 6]))\nopen(\"left\", \"w\")\n"}'
call run_python '{"script_path":"main.py"}'
grep -qF 'IndexError: list index out of range' target/answer || fail "it did not fail"
call run_pytest '{}'
grep -qF '\"place\":\"src/shop/cart.py:2\"' target/answer || fail "the test did not fail"
call write_python_file '{"path":"src/shop/cart.py","source_code":"def mean(xs):\n    return sum(xs) / len(x)\n"}'
call check_python_code '{}'
grep -qF "undefined name 'x'" target/answer || fail "the mistake was not found"
call write_python_file '{"path":"src/shop/cart.py","source_code":"def mean(xs):\n    return sum(xs) / len(xs)\n"}'
call check_python_code '{}'
grep -qF '\"problems\":[]' target/answer || fail "a problem is left"
call run_pytest '{}'
grep -qF '\"passed\":1' target/answer || fail "the test does not pass"
call run_python '{"script_path":"main.py"}'
grep -qF '\"stdout\":\"3.0\\n\"' target/answer || fail "it does not run"
call list_python_packages '{}'
grep -qF pytest target/answer || fail "no packages"
[[ $(ask -X DELETE -o /dev/null -w '%{http_code}' "$address/contexts/$context") == 200 ]] || fail "not ended"
systemctl stop $NAME.service

say 120 "Stopped and killed, while jobs run"
# lifecycle GROUP FOLDER COMMAND…: with the service of tests/ending.rs, which has jobs.
processes() { find "$1" -name cgroup.procs -exec cat {} + 2>/dev/null | sort; }
full() { [[ $(processes "$1/work" | wc -l) == 15 ]]; }
none_of() {
    local process
    for process in $1; do
        if [[ -e /proc/$process ]]; then return 1; fi
    done
}
lifecycle() {
    local group=$1 folder=$2 ctl=("${@:3}") before homes
    "${ctl[@]}" start $NAME.service
    soon "the jobs run" full "$group"
    before=$(processes "$group")
    "${ctl[@]}" stop $NAME.service
    none_of "$before" || fail "a process is left"
    [[ ! -e $group && -z $(ls -A "$folder") ]] || fail "something is left"
    [[ $("${ctl[@]}" show -P Result $NAME.service) == success ]] || fail "it did not end well"

    "${ctl[@]}" start $NAME.service
    soon "the jobs run" full "$group"
    before=$(processes "$group")
    homes=$(ls -A "$folder")
    "${ctl[@]}" kill --kill-whom=main --signal=KILL $NAME.service
    soon "the old ones are gone" none_of "$before"
    soon "it runs again" full "$group"
    # One, and another one.
    [[ $(ls -A "$folder") =~ ^$NAME-[0-9a-f]{32}$ && $(ls -A "$folder") != "$homes" ]] ||
        fail "a folder is left"
    "${ctl[@]}" stop $NAME.service
    [[ ! -e $group && -z $(ls -A "$folder") ]] || fail "something is left"
}
jobs="ExecStart=$PWD/$(tests ending) --exact a_service_with_jobs --ignored --nocapture"
instead /etc/systemd/system "$jobs" "Environment=PARENT=$CACHE" "ReadWritePaths=$PWD/target/tmp"
systemctl daemon-reload
lifecycle "$GROUP" "$CACHE" systemctl
rm /etc/systemd/system/$NAME.service.d/test.conf
systemctl daemon-reload

id=$(id -u "$SUDO_USER")
home=$(getent passwd "$SUDO_USER" | cut -d: -f6)
as() { setpriv --reuid "$id" --regid "$id" --init-groups env "HOME=$home" "XDG_RUNTIME_DIR=/run/user/$id" "$@"; }

say 180 "From another machine, by SSH with certificates"
# The same computer, with a network of its own, so that its 127.0.0.1 is another one.
ip netns add other
ip link add cable type veth peer name end netns other
ip addr add 10.99.0.1/24 dev cable
ip link set cable up
ip -n other addr add 10.99.0.2/24 dev end
ip -n other link set end up
ip -n other link set lo up
# The keys of docs/spec.md, on the side of the client.
lab=$(as mktemp -d /var/tmp/sandbox-test-XXXXXX)
as mkdir -m 700 "$lab/run"
for key in user_ca host_ca client; do as ssh-keygen -q -t ed25519 -N '' -f "$lab/$key"; done
as ssh-keygen -q -s "$lab/user_ca" -I laptop -n sandbox-client -V +52w \
    -O clear -O permit-port-forwarding "$lab/client.pub"
install -m 644 -o "$id" /etc/ssh/ssh_host_ed25519_key.pub "$lab/"
as ssh-keygen -q -s "$lab/host_ca" -h -I sandbox-host -n sandbox-host "$lab/ssh_host_ed25519_key.pub"
echo "@cert-authority sandbox-host $(<"$lab/host_ca.pub")" >"$lab/known_hosts"
printf '%s\n' "Host sandbox-host" "HostName 10.99.0.1" "HostKeyAlias sandbox-host" \
    "IdentityFile $lab/client" "UserKnownHostsFile $lab/known_hosts" >"$lab/config"
# And on the side of the service, with the lines as they are there.
install -m 644 "$lab/ssh_host_ed25519_key-cert.pub" /etc/ssh/
install -m 644 "$lab/user_ca.pub" /etc/ssh/sandbox_user_ca.pub
echo sandbox-client >/etc/ssh/sandbox_principals
: >/etc/ssh/sandbox_revoked
sed -n '/^HostCertificate /,/^ *ForceCommand /p' docs/spec.md >/etc/ssh/sshd_config.d/20-sandbox.conf
mkdir -p /run/sshd
sshd -t
systemctl restart ssh
systemctl reset-failed $NAME.service
systemctl start $NAME.service
soon "the service runs" ready

there() { ip netns exec other setpriv --reuid "$id" --regid "$id" --init-groups env "HOME=$home" "$@"; }
found=$lab/run/tool-servers/$NAME.json
there "XDG_RUNTIME_DIR=$lab/run" /usr/local/bin/$NAME connect --config "$lab/config" sandbox-host \
    2>"$lab/said" &
connect=$!
trap 'unwatch; cat "$lab/said"; kill $server $access $connect 2>/dev/null || true' EXIT
# It answers there, with the secret from there.
answers() {
    local secret
    secret=$(grep -oE '[0-9a-f]{64}' "$found" 2>/dev/null) || return
    there curl -sf --max-time 5 -H "Authorization: Bearer $secret" http://127.0.0.1:7391/v1/info |
        grep -qF '"name":"debug-sandbox-service"'
}
soon "the service can be used from there" answers
grep -qF '"machine":"sandbox-host"' "$found" || fail "the name of the machine"
before=$(<"$found")
systemctl kill --kill-whom=main --signal=KILL $NAME.service
another() { [[ -e $found && $(<"$found") != "$before" ]] && answers; }
soon "it can be used again" another
# The cable is pulled. It takes up to 30 s until ssh is sure.
ip link set cable down
gone() { [[ ! -e $found ]]; }
for _ in {1..30}; do
    if gone; then break; fi
    sleep 1
done
soon "the file is gone" gone
ip link set cable up
for _ in {1..20}; do
    if answers; then break; fi
    sleep 1
done
soon "it can be used after that" answers
kill -KILL "$(pgrep -f "^ssh .*$lab/config|^/usr/bin/ssh .*$lab/config")"
soon "the file is gone" gone
soon "it can be used after that" answers
kill "$(pgrep -f "^/usr/local/bin/$NAME connect")"
wait "$connect" || fail "connect did not end well"
connect=
gone || fail "the file is left"
if pgrep -f "$lab/config"; then fail "ssh is left"; fi
if grep -E '[0-9a-f]{64}' "$lab/said"; then fail "the secret is shown"; fi
# Without its rules, the client is not let in.
echo another >/etc/ssh/sandbox_principals
there "XDG_RUNTIME_DIR=$lab/run" timeout 5 /usr/local/bin/$NAME connect --config "$lab/config" \
    sandbox-host 2>&1 | tee "$lab/refused" || true
grep -qF 'the login was refused' "$lab/refused" || fail "another name is let in"
rm /etc/ssh/sshd_config.d/20-sandbox.conf
systemctl restart ssh

say 180 "The unit of a user, with nobody logged in"
# They have the same port.
systemctl disable --now $NAME.service $NAME.socket
chown -R "$SUDO_USER" target/tmp
loginctl enable-linger "$SUDO_USER"
soon "the user's systemd" test -S "/run/user/$id/bus"
as install -D -m 755 target/debug/$NAME "$home/.local/bin/$NAME"
as install -D -m 644 systemd/user/$NAME.service "$home/.config/systemd/user/$NAME.service"
as systemctl --user daemon-reload
as systemctl --user enable --now $NAME.service
group=$(as systemctl --user show -P ControlGroup $NAME.service)
group=/sys/fs/cgroup$group
file=/run/user/$id/tool-servers/$NAME.json
soon "the service runs" test -e "$file"
[[ -d $group/work && $(stat -c '%u %a' "$file") == "$id 600" ]] || fail "not as it should be"
interface "$file" as || fail "the interface"
as systemctl --user stop $NAME.service
[[ ! -e $group && ! -e $file ]] || fail "something is left"
# The one that connects. It goes on trying if there is no such machine.
unit=debug-sandbox-connect@no-machine.invalid.service
as install -m 644 systemd/user/debug-sandbox-connect@.service "$home/.config/systemd/user/"
as systemctl --user daemon-reload
as systemctl --user start "$unit"
# Not by --user-unit, which means the units of root here.
tries() { journalctl "_SYSTEMD_USER_UNIT=$unit" -o cat --no-pager | grep -F 'no connection to no-machine.invalid: '; }
soon "it tries" tries
as systemctl --user stop "$unit"
[[ $(as systemctl --user show -P Result "$unit") == success ]] || fail "it did not end well"
folder=$(as mktemp -d /var/tmp/sandbox-test-XXXXXX)
as bash -c "$(declare -f instead); NAME=$NAME; instead \"\$@\"" - "$home/.config/systemd/user" \
    "$jobs" "Environment=PARENT=$folder"
as systemctl --user daemon-reload
lifecycle "$group" "$folder" as systemctl --user

say 90 "All is well"
systemd-analyze security --no-pager $NAME.service | tail -1
