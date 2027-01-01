# debug-sandbox-service

Runs programs that nobody has checked, such as those that a language model has just written, in a sandbox on Linux. A client sends files and calls by HTTP, and gets back what the program did.

**What it does today:** a client can put the files of a Python program there, check them for mistakes, run them, and run their tests. These are [the 6 Python tools](docs/python.md). The client can be on the same computer, or [on another one, by SSH](docs/ssh.md).

**What it does not do yet:** build or run programs in assembler and C, debug with GDB or a debugger for Python, and speak MCP. [The specification](docs/spec.md) and [the tools for assembler and C](docs/tools.md) describe what is planned.

## How programs are kept in

- **They see little:** the files that the client sent, and the programs and libraries of the system. No other files of the user, no other processes, and no network
- **They get little:** 30 seconds for a program and 60 for tests, unless the call says otherwise, and never more than 2 minutes; 512 MB of memory, 2 processor cores, and 64 processes and threads
- **They leave nothing.** What a program writes is gone when it ends, and the files of the client are deleted at the end of the dialog
- **Only programs with the secret of the service can use it,** and no web page can. It listens only on `127.0.0.1`

**A sandbox shares Linux with its computer,** so a mistake in Linux could let a program out. That is why the service is meant for [a machine of its own](docs/spec.md#isolating-the-machine), with nothing of value on it. It also runs on your own computer, which protects less.

## What it needs

- Ubuntu 26.04 on x86-64. Nothing else was tried. The program itself needs glibc 2.34 or newer, and Ubuntu 26.04 has 2.43
- From Ubuntu: `bwrap` and Python, with pytest and pyflakes
- A client. The first one is [yoke](https://github.com/davidbarkhuizen/yoke), a work environment for the terminal with language models, 0.10.0 or newer. Any program can be one that has the [common interface for tool servers](https://github.com/davidbarkhuizen/yoke/blob/main/docs/spec-tool-servers.md)

## Installing it

[The releases](https://github.com/davidbarkhuizen/debug-sandbox-service/releases) have a package with all that is needed: the program, its units for systemd, the script that sets up a machine, and these documents. [Setting up](docs/setup.md) leads through it, for one computer or for two. It can also be [built from its source](docs/setup.md#from-its-source), with Rust 1.96 or later.

## Where to go on

| To | Read |
|---|---|
| Set it up | [Setting up](docs/setup.md), for one computer or for two. It leads on to the rest |
| Know what the tools take and give | [The Python tools](docs/python.md) |
| Know how it works, and why | [The specification](docs/spec.md) |
| See what was tested, and what nobody has tried | [Requirements and checks](docs/checks.md) |

## Licence

[MIT](LICENSE)
