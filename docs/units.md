# The units of systemd

Two ways to run the service. It has [the first tools for Python](python.md).

| | For | File |
|---|---|---|
| **Unit of the system** | A machine of its own, which [docs/setup.md](setup.md) prepares | `systemd/debug-sandbox-service.service` and `.socket` |
| **Unit of a user** | The client's own computer, for a start or for tests | `systemd/user/debug-sandbox-service.service` |

What was not tried yet is in [docs/checks.md](checks.md).

## On a machine of its own

After `setup/setup.sh`. The program is built on another computer with the same system, and copied:

```
sudo install -m 755 debug-sandbox-service /usr/local/bin/
sudo install -m 644 systemd/debug-sandbox-service.service systemd/debug-sandbox-service.socket /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now debug-sandbox-service.socket debug-sandbox-service.service
```

- **See what it does:** `systemctl status debug-sandbox-service`, and `journalctl -u debug-sandbox-service`
- **Stop it:** `sudo systemctl stop debug-sandbox-service.socket debug-sandbox-service.service`. If only the service is stopped, the next connection starts it again
- **The address and the secret for clients** are in `/run/debug-sandbox-service/service.json`. Only the group `sandbox-client` can read it. The secret is new at each start
- **Without the firewall, it does not run.** If `debug-sandbox-firewall.service` is stopped, the service stops too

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

## How they are tested

`systemd/test.sh` runs in CI, on a virtual machine that is thrown away. It installs both units and then:

- runs the tests of the limits and of the sandbox **in the unit of the system,** with all its settings
- **checks, runs and tests a Python program** as the account of the clients: it fails, is repaired, and runs again
- **tries the common interface** (`tests/interface.rs`) against both units as they run, and as the account of the clients. Another account cannot read the secret
- runs `access` as the account of the clients, while the service is stopped, started and killed: each time it prints the new secret, and never an old one after it
- stops the service, and kills it, while jobs run: no process, no group and no folder is left
- takes the firewall away: the service stops, and does not start
- **tries the ways out,** each also from outside the unit with the same account. What does not work there shows nothing. It tries each socket that the machine has, the name server, the internet, and writing to folders. Then the same without the rules of the firewall
