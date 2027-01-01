# debug-sandbox-service

A service to build, run and debug native programs in a sandbox: over HTTP for any client, with the [common interface for tool servers](https://github.com/davidbarkhuizen/yoke/blob/main/docs/spec-tool-servers.md), and later as an MCP server for agents.

**Status: being built, and not usable yet.** It runs, and clients find it, but it can only take the files of a Python program, and not run it. What it will do is in [the specification](docs/spec.md) and the descriptions of its tools, [for assembler and C](docs/tools.md) and [for Python](docs/python.md).

- **Live debugging:** start a program under GDB, stop it, look at registers and memory, and go on from there, over as many calls as needed
- **For programs that nobody has checked,** such as those that a language model has just written: no network, no files of the user, and limits on time, memory and processes
- **Meant for a machine of its own** in a private network
- **At first** for Linux on x86-64, with assembler (GNU, NASM) and C

Its first client will be [yoke](https://github.com/davidbarkhuizen/yoke), an LLM-integrated work environment for the terminal.

[Setting up the machine](docs/setup.md) can be done already.

## Licence

[MIT](LICENSE)
