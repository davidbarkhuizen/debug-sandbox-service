# The units of systemd

Two ways to run the service, and one to reach it from another computer. [Setting up](setup.md#one-computer-or-two) says which of them you need, and in which order.

| | For | File |
|---|---|---|
| **Unit of the system** | A machine of its own, which [docs/setup.md](setup.md) prepares | `systemd/debug-sandbox-service.service` and `.socket` |
| **Unit of a user** | The client's own computer, for a start or for tests | `systemd/user/debug-sandbox-service.service` |
| **Unit that connects,** also of a user | The client's own computer, if the service is on another one | `systemd/user/debug-sandbox-connect@.service` |

What was not tried yet is in [docs/checks.md](checks.md#open-checks).

## Building the program

On the client, also if the service will run on a machine of its own. So that one needs no Rust. The client needs Ubuntu 26.04 on x86-64 too, and [Rust](https://rustup.rs) 1.96 or later. Then:

```
sudo apt update && sudo apt install -y git gcc libc6-dev
git clone https://github.com/davidbarkhuizen/debug-sandbox-service
cd debug-sandbox-service
cargo build --release --locked
```

The program is then `target/release/debug-sandbox-service`. It is the same one for the service and for the client. **All commands below for the client** are for this folder, the one of the repository.

## On a machine of its own

After [`setup/setup.sh`](setup.md), which has left the folder of this repository there, in your home. First on the client:

```
scp target/release/debug-sandbox-service me@192.168.1.20:debug-sandbox-service/
```

That puts the program into that folder, which has to be at the same version: `git log -1 --oneline` says it on both. Then on the machine:

```
cd ~/debug-sandbox-service
sudo install -m 755 debug-sandbox-service /usr/local/bin/
sudo install -m 644 systemd/debug-sandbox-service.service systemd/debug-sandbox-service.socket /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now debug-sandbox-service.socket debug-sandbox-service.service
```

- **See what it does:** `systemctl status debug-sandbox-service`, and `journalctl -u debug-sandbox-service`. Once it has begun, it says `debug-sandbox-service … at http://127.0.0.1:7391`
- **Stop it:** `sudo systemctl stop debug-sandbox-service.socket debug-sandbox-service.service`. If only the service is stopped, the next connection starts it again
- **The address and the secret for clients** are in `/run/debug-sandbox-service/service.json`. Only the group `sandbox-client` can read it. The secret is new at each start
- **After a new version,** run `git pull` in both folders, [`setup/setup.sh` again](setup.md#3-run-the-script) on the machine, and build. Copy and install the new files in the same way, and then `sudo systemctl daemon-reload && sudo systemctl restart debug-sandbox-service`. Clients get the new secret by themselves. Put the same version [on each client](#from-another-computer)
- **Without the firewall, it does not run.** If `debug-sandbox-firewall.service` is stopped, the service stops too
- **After a restart,** it starts by itself, with nobody logged in. This was tried on a machine of its own on 1 January 2027: first the firewall came, then the service, then the network, and `setup/check.sh` said that the machine is ready

Next, [connect the client](ssh.md).

### What the unit closes

The sandbox is the border for the programs. The unit is for one that got out of it, or for a mistake in the service.

| | By |
|---|---|
| **No network at all,** also not the name server of the machine, and not the sockets of the system that have no file | `PrivateNetwork=yes`. So systemd opens port 7391, and passes it on as the standard input |
| No sockets of the system: D-Bus, the name service, containers | `/run` is empty in the unit, but for the service's own folder with the file for clients (`BindPaths=`) |
| Nothing can be written but its own folders, its own `/tmp` and `/var/tmp`, and `/dev/shm`. `/home` is not there | `ProtectSystem=strict`, `PrivateTmp=yes`, `ProtectHome=yes` |
| No rights of an administrator, and no way to get them | `CapabilityBoundingSet=`, `NoNewPrivileges=yes` |
| No disks, no message queues and no System V memory of others, no rare kinds of sockets | `PrivateDevices=yes`, `PrivateIPC=yes`, `RestrictAddressFamilies=` |

The firewall holds too if the unit is changed by mistake, and the other way round.

**Some usual settings are missing, as they break something.** The unit names them, with the reason. One was a surprise: with `RestrictSUIDSGID=yes`, systemd refuses the call `openat2`, by which the service opens its files safely. It cannot look into the arguments of that call, and answers that Linux does not have it.

## On your own computer

After [building the program](#building-the-program), in the same folder. The first line is for what the service uses:

```
sudo apt install -y bubblewrap python3 python3-pytest python3-pyflakes
install -D -m 755 target/release/debug-sandbox-service ~/.local/bin/debug-sandbox-service
install -D -m 644 systemd/user/debug-sandbox-service.service ~/.config/systemd/user/debug-sandbox-service.service
systemctl --user daemon-reload
systemctl --user enable --now debug-sandbox-service.service
```

Then `journalctl --user -u debug-sandbox-service -o cat` ends with `debug-sandbox-service … at http://127.0.0.1:7391`.

- **Clients such as yoke find it** by `$XDG_RUNTIME_DIR/tool-servers/debug-sandbox-service.json`. yoke offers its tools only [if its settings say so](#turning-it-on-in-yoke)
- **If another program has port 7391,** the service does not start, and says so. `serve --port NUMBER` in a changed unit gives it another one
- **A client can show a problem about `kernel.core_pattern`.** Ubuntu Desktop has a program, `apport`, that looks at each crash, outside the sandbox. The service keeps crashes in the sandbox from it [in another way](spec.md#8-the-sandbox), so this can stay as it is
- **After a new version,** run `git pull`, build and install the files in the same way, and then `systemctl --user daemon-reload && systemctl --user restart debug-sandbox-service`

**This protects less.** The service runs with all your rights, and there is no firewall for it. Only the sandbox stands between a program and your files. It runs while you are logged in. `loginctl enable-linger` lets it run without that, which [was not tried after a restart](checks.md#open-checks).

## Turning it on in yoke

The same for one computer and for two. In `~/.config/yoke/llm.toml`, for dialogs that begin afterwards:

```toml
[toolboxes]
python = "offer"
```

yoke needs no address. It has to be a version after 0.9.0: earlier ones send files without their folders, and the service refuses these.

## From another computer

The unit runs `debug-sandbox-service connect NAME`. Clients such as yoke then find the service as if it ran here. **[Connecting the client](ssh.md) has all steps,** with the keys, the certificates, the SSH server of the machine and [this unit](ssh.md#5-connect). What follows is for later.

- **For a try,** `~/.local/bin/debug-sandbox-service connect sandbox-host` does the same in a terminal, until `Ctrl+C`. The unit must not run then
- **After a new version,** run `git pull`, build and install the two files as [in the guide](ssh.md#5-connect), and then `systemctl --user daemon-reload && systemctl --user restart debug-sandbox-connect@sandbox-host`
- **After a restart of the client's computer** (Ubuntu 26.04 Desktop), the unit came back by itself: it started at login, and could use the service 2 seconds later. This was tried on 1 January 2027, with a key that has no passphrase. One with a passphrase is [still to be tried](checks.md#open-checks)

**What it says,** in `journalctl --user -u 'debug-sandbox-connect@*'`. It says each thing once, and again when it has changed. After the seventh failure it tries each minute, without a word:

| | |
|---|---|
| `connected to …`, `the service on … can be used` | All is well |
| `the service does not run on …` | The connection is there. Look at the service on that machine |
| `port 7391 of this computer cannot be used` | Another program has it here, often this service or another `ssh`. `ss -ltnp 'sport = :7391'` says which |
| `another program has written tool-servers/…` | The same, with another port. Or a service was killed here, and left its file |
| `the login was refused` | The key is not in `ssh-agent`, or there is no certificate beside it. Or the certificate is over, revoked, of another authority, or for another name. `journalctl -u ssh` on the machine says which of these |
| `the certificate … ends in … days`, `… is over` | Sign the key anew, and put the new file in the place of the old one. Nothing has to be started again |
| `no certificate for sandbox-client was found` | It looked beside the keys that `ssh -G sandbox-host` names |
| `known_hosts has no authority …` | The line `@cert-authority` in `~/.ssh/known_hosts` is missing, or has another name or another key |
| `name is not a listed principal` | The machine's certificate has another name. Make that the `HostKeyAlias` |
| `the machine has no certificate` | `HostCertificate` is missing in the configuration of its SSH server |
| `Connection timed out`, `No route to host` | The machine is off, has another address, or its firewall does not let this computer in |
| `no answer within 30 seconds` | The SSH server or `ssh-agent` waits for something |
| `another connect is running` | One in a terminal, or a unit for another machine. There can be only one |

## How they are tested

`systemd/test.sh` runs in CI, on a virtual machine that is thrown away. It installs the units and then:

- runs the tests of the sandbox, its limits and the Python tools **in the unit of the system,** with all its settings
- **checks, runs and tests a Python program** as the account of the clients: it fails, is repaired, and runs again
- **tries the common interface** (`tests/interface.rs`) against both units as they run, and as the account of the clients. Another account cannot read the secret
- runs `access` as the account of the clients, while the service is stopped, started and killed: each time it prints the new secret, and never an old one after it
- stops the service, and kills it, while jobs run, as a unit of the system and as one of a user: no process, no group and no folder is left
- **reaches the service from a second network** by `connect`, with the lines for the SSH server from the specification: the service is killed, the cable is pulled, `ssh` is killed, and each time the client can use it again
- takes the firewall away: the service stops, and does not start
- **tries the ways out,** each also from outside the unit with the same account. What does not work there shows nothing. It tries each socket that the machine has, the name server, the internet, and writing to folders. Then the same without the rules of the firewall
