# Connecting another computer

How a client, such as the computer on which yoke runs, gets to the service on [a machine of its own](setup.md): by SSH, with certificates. [The specification](spec.md#from-another-machine-ssh-with-certificates) says why, and how it works. Steps 1 to 6 were gone through with two computers on 1 January 2027. What comes under [Later](#later) was not tried yet.

**Before this:** the machine is [set up](setup.md), the service [runs on it](units.md#on-a-machine-of-its-own), and you can log in there with a key and your own account, here `me@192.168.1.20`. Put your own name and address in its place. The name `sandbox-host` can stay as it is.

| Where | What is done |
|---|---|
| Client | [1. Make the keys](#1-make-the-keys), [2. sign](#2-sign) and [3. put the authorities away](#3-put-the-authorities-away) |
| Machine | [4. Set up its SSH server](#4-set-up-the-ssh-server-of-the-machine) |
| Client | [5. Connect](#5-connect), and [6. try what must not work](#6-try-what-must-not-work) |

## 1. Make the keys

On the client, in a folder in memory, which is gone when you log out:

```
mkdir -m 700 $XDG_RUNTIME_DIR/sandbox-keys
cd $XDG_RUNTIME_DIR/sandbox-keys
ssh-keygen -t ed25519 -C sandbox-user-ca -f user_ca
ssh-keygen -t ed25519 -C sandbox-host-ca -f host_ca
ssh-keygen -t ed25519 -C sandbox-client -f ~/.ssh/sandbox
```

- **`user_ca` and `host_ca` are the authorities.** Who has the first one can make a login for the service, and who has the second one can pretend to be the machine. Give each a good passphrase
- **`~/.ssh/sandbox` is the key of this client.** With a passphrase, it has to be [in `ssh-agent`](units.md#from-another-computer) after each start of the computer

## 2. Sign

Still in that folder. It asks for the passphrases of the authorities:

```
scp me@192.168.1.20:/etc/ssh/ssh_host_ed25519_key.pub .
ssh-keygen -s user_ca -I laptop -n sandbox-client -V +52w -O clear -O permit-port-forwarding ~/.ssh/sandbox.pub
ssh-keygen -s host_ca -h -I sandbox-host -n sandbox-host ssh_host_ed25519_key.pub
```

- **`-n sandbox-client` is the account** on the machine, and `-I laptop` only a name for its log
- **`-n sandbox-host` is the name of the machine** for the client. It need not be its hostname. But it is the same in three more places: `known_hosts`, `HostKeyAlias`, and behind the `@` of the unit
- The client's certificate is now `~/.ssh/sandbox-cert.pub`. It has to stay beside the key, with this name. It ends after 52 weeks, and the machine's has no end
- **Look at them:** `ssh-keygen -Lf ~/.ssh/sandbox-cert.pub`, and the same with `ssh_host_ed25519_key-cert.pub`

## 3. Put the authorities away

They are only needed for signing. Copy all four files to a USB stick, and compare the two that are secret. `cmp` says nothing if they are the same:

```
cp user_ca user_ca.pub host_ca host_ca.pub /media/STICK/
sync
cmp user_ca /media/STICK/user_ca && cmp host_ca /media/STICK/host_ca && rm user_ca host_ca
```

Then eject the stick, and keep it away from both computers.

**Keys cannot be used on a stick with FAT,** as most have: everybody can read all files there, and `ssh-keygen` refuses such a key (`UNPROTECTED PRIVATE KEY FILE`). For signing, copy them into a folder in memory as above, with `chmod 600`. On the stick, only the passphrase protects them.

## 4. Set up the SSH server of the machine

First copy what is public there:

```
scp user_ca.pub ssh_host_ed25519_key-cert.pub me@192.168.1.20:
```

**A mistake here can shut you out.** Keep a connection to the machine open until the end, and have its screen and keyboard at hand. Then there, in the folder of this repository:

```
sudo install -m 644 ~/ssh_host_ed25519_key-cert.pub /etc/ssh/ssh_host_ed25519_key-cert.pub
sudo install -m 644 ~/user_ca.pub /etc/ssh/sandbox_user_ca.pub
echo sandbox-client | sudo tee /etc/ssh/sandbox_principals
sudo touch /etc/ssh/sandbox_revoked
sed -n '/^HostCertificate /,/^ *ForceCommand /p' docs/spec.md | sudo tee /etc/ssh/sshd_config.d/20-sandbox.conf
```

The last line takes the configuration from [the specification](spec.md#from-another-machine-ssh-with-certificates), from where the tests take it too. It shows 17 lines, from `HostCertificate` to `ForceCommand`. Then look whether all is there. The second command has to say nothing:

```
ls -l /etc/ssh/sandbox_principals /etc/ssh/sandbox_revoked /etc/ssh/sandbox_user_ca.pub /etc/ssh/ssh_host_ed25519_key-cert.pub
sudo sshd -t
```

**`sshd -t` does not notice if `sandbox_revoked` is missing.** Without that file, nobody can log in with a key, also not you. So the first command counts as well. It is empty until a key is revoked.

```
sudo systemctl restart ssh
```

Connections that are open stay. **Try a new one from the client** before you close the old one: `ssh me@192.168.1.20 hostname`. If that fails, go back by the old one:

```
sudo rm /etc/ssh/sshd_config.d/20-sandbox.conf
sudo systemctl restart ssh
```

## 5. Connect

On the client, still in the folder with the keys. The name in this line is the one of step 2:

```
echo "@cert-authority sandbox-host $(cat host_ca.pub)" >> ~/.ssh/known_hosts
```

Then [the entry in `~/.ssh/config`, the program and the unit](units.md#from-another-computer). Soon after that, this has to end with `the service on sandbox-host can be used`:

```
journalctl --user -u 'debug-sandbox-connect@*' -o cat
```

[The table there](units.md#from-another-computer) says what other messages mean. yoke then finds the service without an address, but offers a box of a server only if its settings say so. In `llm.toml`, for dialogs that begin afterwards:

```toml
[toolboxes]
python = "offer"
```

## 6. Try what must not work

Each time as the account of the clients, from the client:

| | Right is |
|---|---|
| `ssh -T -l sandbox-client sandbox-host id \| cut -c1-60` | A line that begins with `{"service":`, and not the answer of `id`. It goes on until `Ctrl+C`. `Could not chdir to home directory` is right too, as the account has none. **Without `cut`, the line shows the secret of the service** |
| `ssh -l sandbox-client -W 127.0.0.1:22 sandbox-host` | `administratively prohibited` |
| `ssh -F none -i ~/.ssh/id_ed25519 -o IdentitiesOnly=yes sandbox-client@192.168.1.20`, with another key of yours | `Permission denied (publickey)` |
| `ssh -o IdentitiesOnly=yes -l me sandbox-host` | `Permission denied (publickey)`: the certificate is not for your own account |

## Later

- **The certificate ends.** `connect` says so from 30 days before. Copy `user_ca` from the stick as in step 3, sign `~/.ssh/sandbox.pub` again as in step 2, and delete the copy. Nothing else changes, and nothing has to be started again
- **A further client** makes a key of its own. Sign that one with another `-I`. On the machine nothing changes, if its firewall lets in the address of the client (`--clients`)
- **A client is lost:** on the machine, add its public key as a line to `/etc/ssh/sandbox_revoked`. It counts from the next login on. To end a connection that is open, restart the machine
- **The machine has another address:** change `HostName` in `~/.ssh/config`. The certificate has only the name, so it stays
- **The machine is installed anew:** it has a new key. Sign that as in step 2, with `host_ca`, and do step 4 again
