# The units of systemd

Two ways to run the service, and one to reach it from another computer. It has [the first tools for Python](python.md).

| | For | File |
|---|---|---|
| **Unit of the system** | A machine of its own, which [docs/setup.md](setup.md) prepares | `systemd/debug-sandbox-service.service` and `.socket` |
| **Unit of a user** | The client's own computer, for a start or for tests | `systemd/user/debug-sandbox-service.service` |
| **Unit that connects,** also of a user | The client's own computer, if the service is on another one | `systemd/user/debug-sandbox-connect@.service` |

What was not tried yet is in [docs/checks.md](checks.md).

## On a machine of its own

After [`setup/setup.sh`](setup.md). The program is built on another computer with the same system and [Rust](https://rustup.rs), so that the machine needs none of that. There, in the folder of this repository:

```
cargo build --release --locked
scp target/release/debug-sandbox-service me@192.168.1.20:debug-sandbox-service/
```

That puts it into the folder of this repository on the machine, which has to be at the same version. Then there, in that folder:

```
sudo install -m 755 debug-sandbox-service /usr/local/bin/
sudo install -m 644 systemd/debug-sandbox-service.service systemd/debug-sandbox-service.socket /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now debug-sandbox-service.socket debug-sandbox-service.service
```

- **See what it does:** `systemctl status debug-sandbox-service`, and `journalctl -u debug-sandbox-service`
- **Stop it:** `sudo systemctl stop debug-sandbox-service.socket debug-sandbox-service.service`. If only the service is stopped, the next connection starts it again
- **The address and the secret for clients** are in `/run/debug-sandbox-service/service.json`. Only the group `sandbox-client` can read it. The secret is new at each start
- **After a new version,** run `setup/setup.sh` again, install the new files in the same way, and then `sudo systemctl daemon-reload && sudo systemctl restart debug-sandbox-service`. Clients get the new secret by themselves. Put the same version on each client
- **Without the firewall, it does not run.** If `debug-sandbox-firewall.service` is stopped, the service stops too
- **After a restart,** it starts by itself, with nobody logged in. This was tried on a machine of its own on 1 January 2027: first the firewall came, then the service, then the network, and `setup/check.sh` said that the machine is ready

### What the unit closes

The sandbox is the border for the programs. The unit is for one that got out of it, or for a mistake in the service.

| | By |
|---|---|
| **No network at all,** also not the name server of the machine, and not the sockets of the system that have no file | `PrivateNetwork=yes`. So systemd opens port 7391, and passes it on as the standard input |
| No sockets of the system: D-Bus, the name service, containers | `/run` is empty in the unit, but for the service's own folder with the file for clients (`BindPaths=`) |
| Nothing can be written but its own folders and its own `/tmp` and `/var/tmp`. `/home` is not there | `ProtectSystem=strict`, `PrivateTmp=yes`, `ProtectHome=yes` |
| No rights of an administrator, and no way to get them | `CapabilityBoundingSet=`, `NoNewPrivileges=yes` |
| No disks, no shared memory of others, no rare kinds of sockets | `PrivateDevices=yes`, `PrivateIPC=yes`, `RestrictAddressFamilies=` |

The firewall holds too if the unit is changed by mistake, and the other way round.

**Some usual settings are missing, as they break something.** The unit names them, with the reason. One was a surprise: with `RestrictSUIDSGID=yes`, systemd refuses the call `openat2`, by which the service opens its files safely. It cannot look into the arguments of that call, and answers that Linux does not have it.

## On your own computer

```
install -D -m 755 debug-sandbox-service ~/.local/bin/debug-sandbox-service
install -D -m 644 systemd/user/debug-sandbox-service.service ~/.config/systemd/user/debug-sandbox-service.service
systemctl --user daemon-reload
systemctl --user enable --now debug-sandbox-service.service
```

Clients such as yoke find it by `$XDG_RUNTIME_DIR/tool-servers/debug-sandbox-service.json`. If another program has port 7391, the service does not start, and says so. `serve --port NUMBER` in a changed unit gives it another one.

**This protects less.** The service runs with all your rights, and there is no firewall for it. Only the sandbox stands between a program and your files. It runs while you are logged in. `loginctl enable-linger` lets it run without that.

## From another computer

The unit runs `debug-sandbox-service connect NAME`. Clients such as yoke then find the service as if it ran here. **[Connecting another computer](ssh.md) has all steps,** with the keys, the certificates and the SSH server of the machine. This is the part for the client.

`ssh` has to know the machine, the key and the authority. In `~/.ssh/config`:

```
Host sandbox-host
    HostName 192.168.1.20
    HostKeyAlias sandbox-host
    IdentityFile ~/.ssh/sandbox
```

- **The certificate** is the file `~/.ssh/sandbox-cert.pub`, beside the key
- **The authority for machines** is one line in `~/.ssh/known_hosts`: `@cert-authority sandbox-host `, and then the content of `host_ca.pub`. The name has to be the one in the machine's certificate
- **If the key has a passphrase,** it has to be in `ssh-agent`: `ssh-add ~/.ssh/sandbox`, after each start of the computer. Units of the user find the agent by `SSH_AUTH_SOCK`, which Ubuntu 26.04 Desktop sets for them. If `systemctl --user show-environment` does not have it, name the socket in the same place, as `IdentityAgent`

```
install -D -m 755 debug-sandbox-service ~/.local/bin/debug-sandbox-service
install -D -m 644 systemd/user/debug-sandbox-connect@.service ~/.config/systemd/user/debug-sandbox-connect@.service
systemctl --user daemon-reload
systemctl --user disable --now debug-sandbox-service.service
systemctl --user enable --now debug-sandbox-connect@sandbox-host.service
```

The fourth line is needed only if the service runs here too, as both have the same port. For a try, `~/.local/bin/debug-sandbox-service connect sandbox-host` does the same in a terminal, until `Ctrl+C`.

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
| `known_hosts has no authority …` | The line `@cert-authority` is missing, or has another name or another key |
| `name is not a listed principal` | The machine's certificate has another name. Make that the `HostKeyAlias` |
| `the machine has no certificate` | `HostCertificate` is missing in the configuration of its SSH server |
| `Connection timed out`, `No route to host` | The machine is off, has another address, or its firewall does not let this computer in |
| `no answer within 30 seconds` | The SSH server or `ssh-agent` waits for something |
| `another connect is running` | One in a terminal, or a unit for another machine. There can be only one |

## How they are tested

`systemd/test.sh` runs in CI, on a virtual machine that is thrown away. It installs both units and then:

- runs the tests of the limits and of the sandbox **in the unit of the system,** with all its settings
- **checks, runs and tests a Python program** as the account of the clients: it fails, is repaired, and runs again
- **tries the common interface** (`tests/interface.rs`) against both units as they run, and as the account of the clients. Another account cannot read the secret
- runs `access` as the account of the clients, while the service is stopped, started and killed: each time it prints the new secret, and never an old one after it
- stops the service, and kills it, while jobs run: no process, no group and no folder is left
- **reaches the service from a second network** by `connect`, with the lines for the SSH server from the specification: the service is killed, the cable is pulled, `ssh` is killed, and each time the client can use it again
- takes the firewall away: the service stops, and does not start
- **tries the ways out,** each also from outside the unit with the same account. What does not work there shows nothing. It tries each socket that the machine has, the name server, the internet, and writing to folders. Then the same without the rules of the firewall
