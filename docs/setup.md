# Setting up the machine

How a clean computer becomes a machine for debug-sandbox-service. [The specification](spec.md#isolating-the-machine) says why it should be one of its own. This prepares all that the service needs. Installing it comes [after that](#later).

## Before you begin

- **The computer:** x86-64, if possible with 4 processor cores and 8 GB of memory. Nothing of value on it: no keys, no mounted folders, no other services. **Installing Ubuntu deletes what is on the disk,** so save what you need first
- **Have a screen and a keyboard at it.** A mistake with the firewall can shut out SSH

## 1. Install Ubuntu

Ubuntu Server 26.04, with the defaults, and:

- an account for you, which may use `sudo`. Not `debug-sandbox` or `sandbox-client`: the script makes these
- "Install OpenSSH server" turned on. If you can, import or copy your public key, so that you can turn passwords off later
- no further packages or snaps

If the router allows it, give the computer a fixed address, and connect to that. After the next step, its name with `.local` is not found any more, as the firewall does not let in such questions.

**Ubuntu Desktop works too,** if it is there already. Such a machine needs no desktop while it runs the service, and each program less is one less to attack. This starts it without one, from the next start on. `graphical.target` brings it back:

```
sudo systemctl set-default multi-user.target
```

**A laptop goes to sleep,** and then nobody reaches it. This turns that off, and `unmask` turns it on again:

```
sudo systemctl mask sleep.target suspend.target hibernate.target hybrid-sleep.target
```

## 2. Run the script

On the new computer. `--clients` names who may reach it by SSH: your network, or better the single computers, each with an address that does not change. It can be given several times.

```
sudo apt update && sudo apt install -y git
git clone https://github.com/davidbarkhuizen/debug-sandbox-service
cd debug-sandbox-service
sudo setup/setup.sh --clients 192.168.1.0/24
```

It says what it will change, and asks. At the end it runs the check. If that asks for a restart, do it, and then:

```
sudo setup/check.sh
```

The last line is `This machine is ready.` If it says that Linux is old, a `note` above says what to do: run the setup again, or restart. Each line above it that begins with `WRONG` says what is not. `note` is only advice.

The script can be run again at any time, for example with other `--clients`. Then only the last ones count.

**After a new version of this repository,** run it once more, with the same `--clients`, as the service can need further packages. Until then, the service names them in `problems`, and all else works:

```
cd debug-sandbox-service && git pull
sudo setup/setup.sh --clients 192.168.1.0/24
```

**Further Python packages** are your choice, from Ubuntu only, such as `sudo apt install python3-numpy`. Programs see them at once. Nothing can be installed by a call.

## What it does

| | Why |
|---|---|
| Installs updates, and `unattended-upgrades` for later ones | A mistake in Linux is the likeliest way out of the sandbox. Updates of Linux itself need a restart. `check.sh` says so, and also if a newer Linux is offered and not installed |
| Installs `bwrap`, Python with pytest and pyflakes, GDB, `strace`, the assemblers, the compiler and the linker | The service uses them |
| Makes the account `debug-sandbox`, without password, login, `sudo` and home | The service runs in it. This is what a program finds if it gets out |
| Makes the account `sandbox-client`, without password | For connections from your computer, later. It has a shell, as the SSH server needs one to run a single fixed command |
| Turns off `apport`, and sets `kernel.core_pattern` to a file | Otherwise each crash in the sandbox starts a program outside of it |
| Sets `kernel.yama.ptrace_scope` to 1 | A program cannot change the debugger that watches it |
| Lets in only SSH, only from `--clients`. Also `ping`, which IPv6 needs in part | Fewer who can try |
| Lets nothing out that comes from `debug-sandbox`, also not to this machine's own name server | A program that got out can neither send anything nor reach your network |
| Lets `sandbox-client` reach only port 7391 of this machine | That is the service |

The rules are in `/etc/debug-sandbox/firewall.nft`. `debug-sandbox-firewall.service` loads them at each start, before the network. They are a table of their own, beside those of others. `ufw` and `nftables.service` must be off, and the script says so if they are not.

**What the firewall does not hold:** administrators and the system itself can still reach the internet, as updates need that. So a program that becomes `root` is not held. And it sees only network packets: a program that got out could still ask the system's name service by its socket. [The unit of the service](units.md) closes that: it has no network and no sockets of the system.

## 3. Turn off passwords for SSH

Advised, and not done by the script, as it could shut you out. Only if you can log in with a key already:

```
echo 'PasswordAuthentication no' | sudo tee /etc/ssh/sshd_config.d/10-no-passwords.conf
sudo sshd -t && sudo systemctl restart ssh
```

Keep the present connection open, and try a second one before you close it.

## Later

[Installing the service and its units](units.md#on-a-machine-of-its-own) comes next, and then [connecting another computer](ssh.md).

## How it is tested

`setup/test.sh` runs in CI, on a virtual machine with Ubuntu 26.04 that is thrown away. It runs the setup twice, once more with a made-up new Linux, which has to be installed and then named as waiting for a restart, and then tries the firewall from a second network address that may come in and one that may not. **That machine is not a clean installation,** as it has many more packages. A restart is not tried there either. It was [tried on a machine of its own](units.md#on-a-machine-of-its-own), and `check.sh` has to be run again after one.
