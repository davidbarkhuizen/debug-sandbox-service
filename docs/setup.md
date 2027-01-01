# Setting up

## One computer or two

| | One: the service runs beside its client | Two: the service has a machine of its own |
|---|---|---|
| For | A start, or tests | Use |
| Between a program and your files | Only the sandbox | The sandbox, and then the network between two computers |
| Steps | 1. [Get the package](#getting-the-package)<br>2. [Install it on your own computer](units.md#on-your-own-computer) | 1. [Set up the machine](#setting-up-the-machine), with the package there<br>2. [Install the service on it](units.md#on-a-machine-of-its-own)<br>3. [Get the package](#getting-the-package) on the client too<br>4. [Connect the client](ssh.md) |

**The client** is the computer on which you work, and **the machine** is the one that runs the programs. Everywhere, `me@192.168.1.20` stands for your account on the machine and its address. Put your own in its place.

## Getting the package

The same for each computer, the client and the machine. It needs neither Rust nor git. In your home:

```
wget https://github.com/davidbarkhuizen/debug-sandbox-service/releases/download/v0.1.0/debug-sandbox-service-0.1.0-x86_64-linux.tar.gz
wget https://github.com/davidbarkhuizen/debug-sandbox-service/releases/download/v0.1.0/debug-sandbox-service-0.1.0-x86_64-linux.tar.gz.sha256
sha256sum -c debug-sandbox-service-0.1.0-x86_64-linux.tar.gz.sha256
tar -xzf debug-sandbox-service-0.1.0-x86_64-linux.tar.gz
cd debug-sandbox-service-0.1.0-x86_64-linux
```

`sha256sum` has to say `OK`. It finds a broken download. Who can change the package on GitHub can change the checksum too.

**All commands for installing and updating are for this folder,** `~/debug-sandbox-service-0.1.0-x86_64-linux`. It has the program `debug-sandbox-service`, its units in `systemd/`, the scripts for the machine in `setup/`, these documents, and the licences. What was installed does not need it any more, but keep it for the later steps.

The program needs glibc 2.34 or newer. Ubuntu 26.04 has 2.43, and nothing else was tried.

### From its source

Instead of the two downloads. It needs Ubuntu 26.04 on x86-64, and [Rust](https://rustup.rs) 1.96 or later, by `rustup`:

```
sudo apt update && sudo apt install -y git gcc libc6-dev
git clone https://github.com/davidbarkhuizen/debug-sandbox-service
cd debug-sandbox-service
tools/package.py
cp target/package/debug-sandbox-service-0.1.0-x86_64-linux.tar.gz* ~
cd
```

That is the newest state. With `--branch v0.1.0`, `git clone` takes the one of the release. Then go on above with `sha256sum`. **For a machine of its own,** build on the client, so that the machine needs no Rust, and copy both files there before you go on:

```
scp debug-sandbox-service-0.1.0-x86_64-linux.tar.gz* me@192.168.1.20:
```

## Setting up the machine

Only for two computers: how a clean computer becomes the machine. [The specification](spec.md#isolating-the-machine) says why it should be one of its own.

## Before you begin

- **The computer:** x86-64, if possible with 4 processor cores and 8 GB of memory. Nothing of value on it: no keys, no mounted folders, no other services. **Installing Ubuntu deletes what is on the disk,** so save what you need first
- **Have a screen and a keyboard at it.** A mistake with the firewall can shut out SSH

## 1. Install Ubuntu

Ubuntu Server 26.04, with the defaults, and:

- an account for you, which may use `sudo`. Not `debug-sandbox` or `sandbox-client`: the script makes these
- "Install OpenSSH server" turned on
- no further packages or snaps

If the router allows it, give the computer a fixed address, and connect to that. After step 3, its name with `.local` is not found any more, as the firewall does not let in such questions.

**Ubuntu Desktop works too,** if it is there already. It has no SSH server at first: `sudo apt update && sudo apt install -y openssh-server`. Such a machine needs no desktop while it runs the service, and each program less is one less to attack. This starts it without one, from the next start on. `graphical.target` brings it back:

```
sudo systemctl set-default multi-user.target
```

**A laptop goes to sleep,** and then nobody reaches it. This turns that off, and `unmask` turns it on again:

```
sudo systemctl mask sleep.target suspend.target hibernate.target hybrid-sleep.target
```

## 2. Log in with a key

On the client. The first line is only for who has no key yet:

```
ssh-keygen -t ed25519
ssh-copy-id me@192.168.1.20
ssh me@192.168.1.20 hostname
```

**At the first connection, `ssh` shows the fingerprint of the machine.** Compare it with what the machine itself says, at its own screen: `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub`. All later steps trust this connection.

## 3. Run the script

On the machine, first [get the package](#getting-the-package). Then, in its folder, run the script. `--clients` names who may reach it by SSH: your network, or better the single computers, each with an address that does not change. It can be given several times.

```
sudo setup/setup.sh --clients 192.168.1.0/24
```

It says what it will change, and asks. At the end it runs the check. If that asks for a restart, do it, and then:

```
sudo setup/check.sh
```

The last line is `This machine is ready.` If it says that Linux is old, a `note` above says what to do: run the setup again, or restart. Each line above it that begins with `WRONG` says what is not. `note` is only advice.

The script can be run again at any time, for example with other `--clients`. Then only the last ones count.

**Further Python packages** are your choice, from Ubuntu only, such as `sudo apt install python3-numpy`. Programs see them at once. Nothing can be installed by a call.

## What it does

| | Why |
|---|---|
| Installs updates, and `unattended-upgrades` for later ones | A mistake in Linux is the likeliest way out of the sandbox. Updates of Linux itself need a restart. `check.sh` says so, and also if a newer Linux is offered and not installed |
| Installs `bwrap`, and Python with pytest and pyflakes | The service uses them |
| Installs GDB, `strace`, the assemblers, the compiler and the linker | For [tools that are not built yet](tools.md). `check.sh` wants them already |
| Makes the account `debug-sandbox`, without password, login, `sudo` and home | The service runs in it. This is what a program finds if it gets out |
| Makes the account `sandbox-client`, without password | For [connections from the client](ssh.md). It has a shell, as the SSH server needs one to run a single fixed command |
| Turns off `apport`, and sets `kernel.core_pattern` to a file | Otherwise each crash in the sandbox starts a program outside of it |
| Sets `kernel.yama.ptrace_scope` to 1 | A program cannot change the debugger that watches it. There is none yet, and the service reports it all the same |
| Lets in only SSH, only from `--clients`. Also `ping`, which IPv6 needs in part | Fewer who can try |
| Lets nothing out that comes from `debug-sandbox`, also not to this machine's own name server | A program that got out can neither send anything nor reach your network |
| Lets `sandbox-client` reach only port 7391 of this machine | That is the service |

The rules are in `/etc/debug-sandbox/firewall.nft`. `debug-sandbox-firewall.service` loads them at each start, before the network. They are a table of their own, beside those of others. `ufw` and `nftables.service` must be off, and the script says so if they are not.

**What the firewall does not hold:** administrators and the system itself can still reach the internet, as updates need that. So a program that becomes `root` is not held. And it sees only network packets: a program that got out could still ask the system's name service by its socket. [The unit of the service](units.md) closes that: it has no network and no sockets of the system.

## 4. Turn off passwords for SSH

Advised, and not done by the script, as it could shut you out. Only if you can log in [with a key](#2-log-in-with-a-key) already. On the machine:

```
echo 'PasswordAuthentication no' | sudo tee /etc/ssh/sshd_config.d/10-no-passwords.conf
sudo sshd -t && sudo systemctl restart ssh
```

Keep the present connection open, and try a second one before you close it.

## What comes next

[Install the service on the machine](units.md#on-a-machine-of-its-own), and then [connect the client](ssh.md).

## After a new version

[Get the new package](#getting-the-package), on both computers if there are two, with the new number in all commands. They have to have the same version. Then, in the new folder:

- **The machine:** run [the script](#3-run-the-script) once more, with the same `--clients`, as the service can need further packages. Without them, the tools that need them say so, and all else works. Then

  ```
  sudo install -m 755 debug-sandbox-service /usr/local/bin/
  sudo install -m 644 systemd/debug-sandbox-service.service systemd/debug-sandbox-service.socket /etc/systemd/system/
  sudo systemctl daemon-reload && sudo systemctl restart debug-sandbox-service
  ```

- **The client of a machine:** the two lines with `install` from [step 5 of its guide](ssh.md#5-connect), and then `systemctl --user daemon-reload && systemctl --user restart debug-sandbox-connect@sandbox-host`
- **One computer for both:** the two lines with `install` from [its guide](units.md#on-your-own-computer), and then `systemctl --user daemon-reload && systemctl --user restart debug-sandbox-service`

Clients get the new secret by themselves. The old folder and its archive can be deleted.

## How it is tested

`setup/test.sh` runs in CI, on a virtual machine with Ubuntu 26.04 that is thrown away. It runs the setup twice, once more with a made-up new Linux, which has to be installed and then named as waiting for a restart, and then tries the firewall from a second network address that may come in and one that may not. **That machine is not a clean installation,** as it has many more packages. A restart is not tried there either. It was [tried on a machine of its own](units.md#on-a-machine-of-its-own), and `check.sh` has to be run again after one.
