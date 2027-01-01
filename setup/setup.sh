#!/bin/bash
# Makes a clean Ubuntu 26.04 into a machine for debug-sandbox-service.
# What it does and why: docs/setup.md. It can be run again at any time.
set -euo pipefail
export LC_ALL=C.UTF-8 PATH=/usr/sbin:/usr/bin:/sbin:/bin

SERVICE=debug-sandbox
CLIENT=sandbox-client
PORT=7391
FOLDER=/etc/debug-sandbox
PACKAGES=(bubblewrap binutils gcc libc6-dev gdb strace nasm openssh-server nftables python3
    python3-pytest python3-pyflakes iproute2 unattended-upgrades)

usage() {
    cat <<EOF
Usage: sudo setup/setup.sh --clients NETWORK [--clients NETWORK …] [--yes]

  --clients NETWORK  who may reach this machine by SSH, such as 192.168.1.0/24
                     or 192.168.1.20. Nobody else can reach anything
  --yes              do not ask before the changes
EOF
}

stop() {
    echo "setup: $*" >&2
    exit 1
}

say() { printf '\n== %s\n' "$*"; }

clients=()
sure=
while (($#)); do
    case $1 in
    --clients)
        (($# > 1)) || stop "--clients needs a network"
        clients+=("$2")
        shift 2
        ;;
    --yes)
        sure=1
        shift
        ;;
    -h | --help)
        usage
        exit 0
        ;;
    *)
        usage >&2
        stop "unknown option: $1"
        ;;
    esac
done

# First all that can be wrong, before anything is changed.
[[ $(id -u) == 0 ]] || stop "run it with sudo"
# shellcheck source=/dev/null
. /etc/os-release
[[ $ID == ubuntu && $VERSION_ID == 26.04 ]] || stop "this is $PRETTY_NAME, and not Ubuntu 26.04"
[[ $(uname -m) == x86_64 ]] || stop "the service is only for x86-64"
[[ -d /run/systemd/system ]] || stop "systemd does not run here"
((${#clients[@]})) || {
    usage >&2
    stop "say with --clients who may reach this machine"
}
command -v python3 >/dev/null || stop "python3 is missing: sudo apt install python3"
if command -v ufw >/dev/null && [[ $(ufw status) == *'Status: active'* ]]; then
    stop "the firewall ufw is on. Two sets of rules are hard to follow: sudo ufw disable"
fi
if systemctl is-enabled --quiet nftables.service 2>/dev/null; then
    stop "nftables.service is on. It deletes all other rules when it starts: sudo systemctl disable --now nftables.service"
fi

# Who is logged in by SSH now must still be able to get in afterwards.
ssh_ports=$(sshd -T 2>/dev/null | awk '$1 == "port" {print $2}' | sort -un || true)
ssh_ports=${ssh_ports:-22}
peers=()
for port in $ssh_ports; do
    while read -r _ _ _ peer _; do
        peer=${peer%:*}
        peer=${peer#[}
        peers+=("${peer%]}")
    done < <(ss -Htn state established "( sport = :$port )")
done
networks=$(python3 -I - "${#clients[@]}" "${clients[@]}" "${peers[@]}" <<'EOF'
import ipaddress, sys
count = int(sys.argv[1])
networks = []
for text in sys.argv[2 : 2 + count]:
    try:
        networks.append(ipaddress.ip_network(text))
    except ValueError as error:
        sys.exit(f"setup: --clients: {error}")
for text in sys.argv[2 + count :]:
    peer = ipaddress.ip_address(text.split("%")[0])
    peer = getattr(peer, "ipv4_mapped", None) or peer
    if not any(peer.version == n.version and peer in n for n in networks) and not peer.is_loopback:
        sys.exit(f"setup: {peer} is logged in by SSH now, and --clients would shut it out")
for version in (4, 6):
    for network in ipaddress.collapse_addresses(n for n in networks if n.version == version):
        print(version, network)
EOF
) || exit 1

cat <<EOF
This changes $(hostname), a machine that should have nothing else on it:

  - installs updates, and: ${PACKAGES[*]}
  - makes the accounts $SERVICE and $CLIENT, without passwords
  - turns off apport, which would look at each crash of a program
  - lets in only SSH (port ${ssh_ports//$'\n'/, }), only from: ${clients[*]}
  - lets nothing out that comes from those two accounts
EOF
if [[ ! $sure ]]; then
    read -r -p "Go on? [y/N] " answer || answer=
    [[ $answer == [yY] ]] || stop "nothing was changed"
fi

say "Packages"
export DEBIAN_FRONTEND=noninteractive NEEDRESTART_MODE=a
apt-get -qq update
# Each new Linux is a package with another name. Without the option, apt keeps it back.
apt-get -qq -y upgrade --with-new-pkgs
apt-get -qq -y install "${PACKAGES[@]}"
# An update of systemd starts it anew, and it does not answer for a moment.
for try in {1..30}; do
    if systemctl show --property Version >/dev/null 2>&1; then break; fi
    ((try < 30)) || stop "systemd does not answer. Restart the machine, and run this again"
    sleep 1
done
systemctl enable --quiet --now ssh.socket 2>/dev/null || systemctl enable --quiet --now ssh.service

say "Accounts"
account() {
    local name=$1 shell=$2
    if ! getent passwd "$name" >/dev/null; then
        useradd --system --user-group --no-create-home --home-dir /nonexistent --shell "$shell" "$name"
    fi
    usermod --shell "$shell" --home /nonexistent --groups '' "$name"
    passwd --quiet --lock "$name"
}
account "$SERVICE" /usr/sbin/nologin
# The SSH server runs its one command by this shell.
account "$CLIENT" /bin/sh

say "Crashes and debuggers"
if systemctl cat apport.service >/dev/null 2>&1; then
    systemctl disable --quiet --now apport.service
    systemctl mask --quiet apport.service
fi
cat >/etc/sysctl.d/90-debug-sandbox.conf <<'EOF'
# By setup/setup.sh of debug-sandbox-service.
# No program is started for a crash.
kernel.core_pattern = core
# A program can only be debugged by the one that started it.
kernel.yama.ptrace_scope = 1
EOF
sysctl --quiet --load /etc/sysctl.d/90-debug-sandbox.conf

say "Firewall"
install -d -m 755 "$FOLDER"
ports=$(tr '\n' ' ' <<<"$ssh_ports" | sed 's/ *$//; s/ /, /g')
of() { awk -v v="$1" '$1 == v {print $2}' <<<"$networks" | paste -sd, | sed 's/,/, /g'; }
{
    cat <<EOF
# By setup/setup.sh of debug-sandbox-service. It is written anew each time.
table inet debug_sandbox
delete table inet debug_sandbox
table inet debug_sandbox {
    counter service_out { }
    counter client_out { }

    chain in {
        type filter hook input priority filter; policy drop;
        ct state established,related accept
        ct state invalid drop
        iif lo accept
        # Without these, IPv6 and finding the size of packets do not work.
        meta l4proto { icmp, ipv6-icmp } accept
        ip6 saddr fe80::/10 udp dport 546 accept
EOF
    [[ -z $(of 4) ]] || echo "        ip saddr { $(of 4) } tcp dport { $ports } accept"
    [[ -z $(of 6) ]] || echo "        ip6 saddr { $(of 6) } tcp dport { $ports } accept"
    cat <<EOF
    }

    chain forward {
        type filter hook forward priority filter; policy drop;
    }

    chain out {
        type filter hook output priority filter; policy accept;
        # Answers only, also within the machine: its name server would pass questions on.
        ct state established,related accept
        meta skuid $(id -u "$SERVICE") counter name service_out reject
        # The end of a connection by SSH. It reaches the service, and nothing else.
        meta skuid $(id -u "$CLIENT") ip daddr 127.0.0.1 tcp dport $PORT accept
        meta skuid $(id -u "$CLIENT") counter name client_out reject
    }
}
EOF
} >"$FOLDER/firewall.nft.new"
nft --check --file "$FOLDER/firewall.nft.new"
mv "$FOLDER/firewall.nft.new" "$FOLDER/firewall.nft"
cat >/etc/systemd/system/debug-sandbox-firewall.service <<EOF
# By setup/setup.sh of debug-sandbox-service.
[Unit]
Description=Firewall for debug-sandbox-service
DefaultDependencies=no
After=local-fs.target
Before=network-pre.target shutdown.target
Wants=network-pre.target
Conflicts=shutdown.target

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/sbin/nft --file $FOLDER/firewall.nft

[Install]
WantedBy=multi-user.target
EOF
systemctl daemon-reload
systemctl enable --quiet debug-sandbox-firewall.service
systemctl restart debug-sandbox-firewall.service

say "Check"
"$(dirname "$(readlink -f "$0")")/check.sh"
if [[ -e /run/reboot-required ]]; then
    echo "The updates need a restart: sudo reboot. Then run setup/check.sh once more."
fi
