#!/bin/bash
# Tries the setup. ONLY for a machine that is thrown away afterwards, as in CI.
set -euxo pipefail
cd "$(dirname "$0")"
[[ ${CI:-} == true ]] || {
    echo "test: only in CI" >&2
    exit 2
}

# The server of this source sometimes refuses a download, and nothing here needs it.
{ grep -rl packages.microsoft.com /etc/apt/sources.list.d || true; } | xargs -r rm -v

# The machines of CI have much that a clean one has not. These take long to update, or fail
# while systemd starts anew.
apt-get -qq -y purge 'php*' firefox google-chrome-stable microsoft-edge-stable azure-cli \
    >/dev/null || apt-get -qq -y purge 'php*' >/dev/null

# Nothing is changed if something is wrong.
for wrong in "" "--clients nonsense --yes" "--clients 10.99.0.1/24 --yes" "--what"; do
    # shellcheck disable=SC2086
    if ./setup.sh $wrong; then exit 1; fi
done
if ./setup.sh --clients 10.99.0.2 </dev/null; then exit 1; fi
if command -v ufw; then
    ufw --force enable
    if ./setup.sh --clients 10.99.0.2 --yes; then exit 1; fi
    ufw --force disable
fi
if getent passwd debug-sandbox; then exit 1; fi
if ./check.sh; then exit 1; fi

./setup.sh --clients 10.99.0.2 --clients fd99::2 --yes
# Again, with the same result. And on a machine that was set up before Python was needed.
cp /etc/debug-sandbox/firewall.nft /tmp/first.nft
apt-get -qq -y purge python3-pytest python3-pyflakes >/dev/null
if ./check.sh; then exit 1; fi
./setup.sh --clients 10.99.0.2 --clients fd99::2 --yes
cmp /tmp/first.nft /etc/debug-sandbox/firewall.nft
[[ $(nft list tables | grep -c debug_sandbox) == 1 ]]

# A new Linux, of made-up packages in a folder: none is downloaded, and nothing starts it. It is a
# package with another name, which the one that is installed needs in its next version.
new=linux-image-9999.0.0-1-$(uname -r | sed 's/.*-//')
mkdir -p /srv/packages
package() { # NAME VERSION [NEEDS]
    local root=/tmp/package file=$1_$2.deb
    rm -rf /tmp/package
    mkdir -p $root/DEBIAN
    printf '%s\n' "Package: $1" "Version: $2" "Architecture: amd64" \
        "Maintainer: Nobody <nobody@example.com>" ${3:+"Depends: $3"} "Description: for a test" \
        >$root/DEBIAN/control
    dpkg-deb --build $root "/srv/packages/$file"
    {
        cat $root/DEBIAN/control
        printf '%s\n' "Filename: ./$file" "Size: $(stat -c %s "/srv/packages/$file")" \
            "SHA256: $(sha256sum "/srv/packages/$file" | cut -d' ' -f1)" ""
    } >>/srv/packages/Packages
}
package linux-image-trial 1
dpkg -i /srv/packages/linux-image-trial_1.deb
./check.sh | tee /tmp/before
if grep -E 'linux-image-trial|9999' /tmp/before; then exit 1; fi
package linux-image-trial 2 "$new"
package "$new" 1
echo 'deb [trusted=yes] file:/srv/packages ./' >/etc/apt/sources.list.d/trial.list
apt-get -qq update
./check.sh | tee /tmp/offered
grep 'offered and not installed: linux-image-trial 2' /tmp/offered
grep 'its Linux is old' /tmp/offered
./setup.sh --clients 10.99.0.2 --clients fd99::2 --yes | tee /tmp/installed
if grep 'offered and not installed: linux-image-trial' /tmp/installed; then exit 1; fi
grep "the newer ${new#linux-image-} is installed. Restart" /tmp/installed
grep 'its Linux is old' /tmp/installed
rm /etc/apt/sources.list.d/trial.list
dpkg --purge linux-image-trial "$new"

# A second machine, by a cable, with an address that may come in and one that may not.
ip netns add other
ip link add cable type veth peer name end netns other
ip addr add 10.99.0.1/24 dev cable
ip addr add fd99::1/64 dev cable nodad
ip link set cable up
ip -n other addr add 10.99.0.2/24 dev end
ip -n other addr add 10.99.0.3/24 dev end
ip -n other addr add fd99::2/64 dev end nodad
ip -n other addr add fd99::3/64 dev end nodad
ip -n other link set end up
python3 -m http.server 8000 --bind :: >/dev/null 2>&1 &
trap 'kill %1' EXIT
reach() {
    ip netns exec other python3 -I -c 'import socket, sys
socket.create_connection((sys.argv[2], int(sys.argv[3])), 2, (sys.argv[1], 0))' "$@"
}
for _ in {1..20}; do
    if (exec 3<>/dev/tcp/127.0.0.1/8000) 2>/dev/null; then break; fi
    sleep 0.5
done
reach 10.99.0.2 10.99.0.1 22
reach fd99::2 fd99::1 22
if reach 10.99.0.3 10.99.0.1 22; then exit 1; fi
if reach fd99::3 fd99::1 22; then exit 1; fi
if reach 10.99.0.2 10.99.0.1 8000; then exit 1; fi
# The same port is open without the firewall, so the test above means something.
systemctl stop debug-sandbox-firewall.service
nft delete table inet debug_sandbox
reach 10.99.0.3 10.99.0.1 8000
if ./check.sh; then exit 1; fi
systemctl start debug-sandbox-firewall.service
./check.sh

# The account of the clients reaches the service's port, and no other one.
python3 -m http.server 7391 --bind 127.0.0.1 >/dev/null 2>&1 &
trap 'kill %1 %2' EXIT
as() { setpriv --reuid "$1" --regid "$1" --clear-groups timeout 3 bash -c "exec 3<>/dev/tcp/127.0.0.1/$2"; }
for _ in {1..20}; do
    if as sandbox-client 7391 2>/dev/null; then break; fi
    sleep 0.5
done
as sandbox-client 7391
if as sandbox-client 8000; then exit 1; fi
if as debug-sandbox 7391; then exit 1; fi
