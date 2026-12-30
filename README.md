# debug-sandbox-service

A service to build, run and debug native programs in a sandbox: over HTTP for any client, and later as an MCP server for agents.

**Status: not built yet.** There is only [the specification](docs/spec.md).

- **Live debugging:** start a program under GDB, stop it, look at registers and memory, and go on from there, over as many requests as needed
- **For programs that nobody has checked,** such as those that a language model has just written: no network, no files of the user, and limits on time, memory and processes
- **Meant for a machine of its own** in a private network
- **At first** for Linux on x86-64, with assembler (GNU, NASM) and C

Its first client will be [yoke](https://github.com/davidbarkhuizen/yoke), an LLM-integrated work environment for the terminal.

## Licence

[MIT](LICENSE)
