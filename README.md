# debug-sandbox-service

A service to build, run and debug native programs in a sandbox: over HTTP for any client, with the [common interface for tool servers](https://github.com/davidbarkhuizen/yoke/blob/main/docs/spec-tool-servers.md), and later as an MCP server for agents.

**Status: being built, and not released yet.** It checks, runs and tests Python programs for its clients, which can also be [on another computer](docs/units.md#from-another-computer). The rest of what it will do is in [the specification](docs/spec.md) and the descriptions of its tools, [for assembler and C](docs/tools.md) and [for Python](docs/python.md).

- **Live debugging:** start a program under GDB, stop it, look at registers and memory, and go on from there, over as many calls as needed
- **For programs that nobody has checked,** such as those that a language model has just written: no network, no files of the user, and limits on time, memory and processes
- **Meant for a machine of its own** in a private network
- **At first** for Linux on x86-64, with assembler (GNU, NASM) and C

Its first client will be [yoke](https://github.com/davidbarkhuizen/yoke), an LLM-integrated work environment for the terminal.

[Setting up the machine](docs/setup.md), [installing the service](docs/units.md) and [connecting another computer](docs/ssh.md) can be done already.

## Licence

[MIT](LICENSE)
