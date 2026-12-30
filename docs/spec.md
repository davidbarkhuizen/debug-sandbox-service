# debug-sandbox-service: specification

A service to build, run and debug programs in a sandbox, over HTTP and as an MCP server. Below, it is called **the service**.

Proposed on 30 December 2026, and approved in general by the owner on the same day. Not built. The needs behind it came from [yoke](https://github.com/davidbarkhuizen/yoke), a text editor, which will be its first client. It can be read without knowing yoke.

**How a claim is known:** **[T]** was tried on one x86-64 machine with Ubuntu, on a system program. **[H]** was read in the help text of a program. **[A]** is assumed. All examples are made up to show the form.

## 1. Purpose

A program with a language model in it, or a person's own tool, wants to build a native program, run it, and look at it closely while it runs. The service does this for them, in a sandbox: over HTTP for any program, and by the Model Context Protocol (MCP) for the agents that speak it.

- **A live debugger is the centre of it.** A client starts a program under a debugger, stops it, looks at registers and memory, decides, and goes on from there, over as many requests as it needs. The state is kept between them.
- **Fine control.** One request does one thing: one instruction, one region of memory, one breakpoint. A competent model decides after each look. Running a whole script again from the start for each question would repeat work, and would lose a state that took long to reach or does not come twice.
- **Untrusted programs.** What is built and run was often written by a model a moment ago. Nobody has checked it.

**Why a service of its own, and not a part of a client**

| Reason | |
|---|---|
| Lifetime | A session lives longer than any request. It has to be timed, limited and cleaned up, also if the client crashes |
| Safety | The part that runs hostile code is small, separate, and can be examined by itself. It never holds a client's keys or files |
| Use | Any client can use it, and any language that makes native programs |
| Tests | It can be tested by itself, without an editor or a model |

**It does not know** what a model or a dialog is, asks nobody for permission, and does not see a client's project. Asking the user is the client's task ([section 10](#10-what-clients-must-do)).

## 2. Scope

**Version 1**

- Linux on x86-64; programs for x86-64
- Building from assembler (GNU, NASM) and C
- Running, with input, output, a time limit, and optionally a list of system calls
- Live debugging with GDB
- Looking at files: disassembly, headers, symbols
- An adapter for MCP ([section 12](#12-the-mcp-adapter))
- Running on the client's machine, or on another one in the same private network ([section 9](#9-where-it-runs-and-who-may-use-it))

**Planned for, but not in version 1:** other languages (Rust, C++), 32-bit programs, profiling (`perf`), memory checking (Valgrind).

**Not included:** attaching to processes that the service did not start; Windows; use by several users; access from the internet; images or containers of the client's choice; a network for the programs.

## 3. Requirements

| ID | Requirement |
|---|---|
| SVC-1 | A client can build, run and debug a program with nothing but HTTP and JSON |
| SVC-2 | A debugger session keeps its state between requests, until the client ends it or it has not been used for a set time |
| SVC-3 | Each action of the debugger is a request of its own: start, step, continue, interrupt, breakpoints, registers, memory, call stack |
| SVC-4 | Each stop says where the program is, why it stopped and what changed. A client can ask for more in the same request |
| SVC-5 | A repeated or late request never moves a program twice |
| SVC-6 | Everything that a client causes to start runs in a sandbox: no network, no files of the user, no environment of the user. Without a working sandbox, nothing is started |
| SVC-7 | Time, memory, processes, files and output are limited. The client is told which limit was reached |
| SVC-8 | Nothing survives its owner: ending a session, a workspace or the service ends all processes below it and deletes their files |
| SVC-9 | Only a client with the secret can use the service, and no web page can |
| SVC-10 | An answer has the same form each time. What was cut off is marked |
| SVC-11 | A missing external program is named, and the rest goes on working. The service installs nothing |
| SVC-12 | The service writes neither sources, nor input or output of programs, to its log |
| SVC-13 | All that the service can do is there over HTTP. The MCP adapter only translates, and can do nothing that a client of the HTTP interface cannot |
| SVC-14 | The service can run on another machine than its clients. Then everything between them is encrypted, and each side can tell that the other is the right one |

## 4. Terms

| Term | Meaning |
|---|---|
| **Workspace** | A private folder with sources and what was built from them. Everything else belongs to one. Workspaces cannot see each other |
| **Job** | A program that runs to its end: an assembler, a linker, or the client's own program |
| **Session** | A live debugger with one program |
| **Stop** | A moment at which the program of a session stands still. They are numbered from 1 |

```
service ── workspace ─┬─ files
                      ├─ jobs      (build, run, inspect)
                      └─ sessions  (live debugger) ── stops 1, 2, 3 …
```

## 5. The interface in general

- **HTTP/1.1 with JSON**, below `/v1`. Within `/v1`, fields and values may be added, and clients must ignore those that they do not know. Nothing is removed or changes its meaning.
- **Unknown fields in a request** are an error. A client learns at once that it misspelt one.
- **Addresses and register values** are text in hexadecimal, such as `"0x401000"`. JSON numbers are often read as floating point, which is not exact above 2^53.
- **Names of files** have 1 to 100 letters, digits, `.`, `_`, `-`, and begin with a letter or digit. A `/` makes folders, at most 8 deep. `..` is refused.
- **Text** that is not UTF-8 has replacement characters, and `"lossy": true`. With `"encoding": "base64"`, it is exact.
- **Cut results** have `"truncated": true` and, where it makes sense, the place to go on from.

### Errors

The status is 4xx or 5xx, and the body is always:

```json
{"error": {"code": "session_busy", "message": "the program is running: wait, or interrupt it", "details": {}}}
```

| Status | `code` | When |
|---|---|---|
| 400 | `invalid_request` | A field is missing, unknown or wrong. `details.field` names it |
| 401 | `unauthorized` | No secret, or a wrong one |
| 403 | `forbidden_origin` | Section 9 |
| 404 | `workspace_not_found`, `file_not_found`, `job_not_found`, `session_not_found` | `details.known` lists what there is, for files |
| 409 | `session_busy` | The program is running |
| 409 | `stop_changed` | `after_stop` is not the last stop. `details.stop` is |
| 409 | `session_exited` | The program has ended. `details` has `exit_code` and `signal` |
| 409 | `file_in_use` | A session has this program open |
| 422 | `no_such_place`, `no_such_register`, `unreadable_memory` | The program has no such thing |
| 424 | `program_missing` | `details.program` is not installed |
| 429 | `too_many` | Of workspaces, sessions or jobs. `details.limit` |
| 503 | `no_sandbox` | `details.reason` |

**A failure of the client's program is no error of the service.** An assembler that finds a mistake, a program that crashes and one that runs out of time are results, with status 200.

### Waiting

Requests that may take long have `wait_ms`: 30,000 by default, at most 60,000. If the time is over, the answer comes with `"status": "running"`, and the client asks again with `GET …?wait_ms=`. So no connection has to stay open for longer, and nothing is lost if one breaks.

## 6. Workspaces, files and jobs

| Request | |
|---|---|
| `GET /v1/info` | Version, limits, whether the sandbox works, and which external programs there are, with their versions |
| `POST /v1/workspaces` | Makes one: `{"id": "w1f3…"}`. The id cannot be guessed |
| `GET /v1/workspaces/{w}` | Its files, jobs and sessions |
| `DELETE /v1/workspaces/{w}` | Ends and deletes all of it. Again is no error |
| `PUT /v1/workspaces/{w}/files/{name}` | Writes a file. The body is the content |
| `GET /v1/workspaces/{w}/files/{name}` | Reads one |
| `POST /v1/workspaces/{w}/jobs` | Starts a job |
| `GET /v1/workspaces/{w}/jobs/{j}` | How it stands. `wait_ms` waits |
| `DELETE /v1/workspaces/{w}/jobs/{j}` | Ends it |

A workspace that no request has used for 30 minutes is deleted. A session of it counts as use only while requests for it come.

### Kinds of job

`{"kind": …, "wait_ms": …}` and:

| `kind` | Fields | Runs |
|---|---|---|
| `assemble` | `assembler`: `gas`, `nasm`; `source`; `output`; `syntax`: `intel`, `att` (only `gas`, required); `include` (folders of the workspace); `flags` | `as`, `nasm` |
| `compile` | `language`: `c`; `source`; `output`; `include`; `flags` | `cc -c` |
| `link` | `objects`; `output`; `libraries`; `entry` (`_start`); `runtime`: `none`, `c` | `ld`, or `cc` for `c`, which adds the start files |
| `run` | `program`; `arguments`; `environment`; `stdin`; `timeout_ms`; `trace`: `none`, `syscalls` | The program, below `strace` if traced |
| `disassemble` | `file`; `section`; `start`, `end` (addresses); `syntax` | `objdump` |
| `headers` | `file` | `readelf` |

`flags` may not name the output, the format or include folders: these have fields of their own, and two answers could contradict each other. Otherwise they are not checked, as the sandbox holds whatever they do. Debug information is always asked for.

**The answer:**

| Field | |
|---|---|
| `id`, `kind`, `status` | `running`, `done` |
| `outcome` | `ok`, `failed` (it ended with an error code), `crashed` (by a signal), `timeout`, `limit` (`limit` names it), `cancelled` |
| `exit_code`, `signal` | One of them is null |
| `stdout`, `stderr`, `duration_ms` | |
| `result` | By kind: `calls` of a trace; `lines` of a disassembly; `architecture`, `entry`, `sections`, `symbols` of headers |

```json
POST /v1/workspaces/w1f3/jobs
{"kind": "assemble", "assembler": "gas", "syntax": "intel", "source": "seven.s", "output": "seven.o"}

{"id": "j1", "kind": "assemble", "status": "done", "outcome": "ok", "exit_code": 0, "signal": null,
 "stdout": "", "stderr": "", "duration_ms": 9}
```

## 7. Sessions

| Request | Does |
|---|---|
| `POST …/sessions` | Starts a program under the debugger, and stops it before its first instruction |
| `GET …/sessions/{s}` | How it stands, with the last stop. `wait_ms` waits for the next one |
| `POST …/sessions/{s}/step` | Goes on by some instructions |
| `POST …/sessions/{s}/continue` | Goes on until something stops it |
| `POST …/sessions/{s}/interrupt` | Stops it now |
| `GET`, `POST …/sessions/{s}/breakpoints` | Lists them, or sets one, also on a change of memory |
| `DELETE …/sessions/{s}/breakpoints/{b}` | Removes one |
| `GET`, `PATCH …/sessions/{s}/registers` | Reads or changes registers |
| `GET`, `PUT …/sessions/{s}/memory` | Reads or changes memory |
| `GET …/sessions/{s}/stack` | The calls that led here |
| `GET …/sessions/{s}/output` | What the program wrote, from a position on |
| `POST …/sessions/{s}/input` | Writes to its input, or closes that |
| `POST …/sessions/{s}/command` | One command of GDB, as text, for all that has no request of its own |
| `DELETE …/sessions/{s}` | Ends it. Again is no error |

### Starting

| Field | | |
|---|---|---|
| `program` | required | A file of the workspace |
| `arguments`, `environment`, `stdin` | | As for `run`. Without `stdin`, the input stays open for `/input` |
| `syntax` | `intel` | Of disassembly |
| `commands` | | Of GDB, before the program starts |
| `report` | | What each stop shows, below |

### States

```
            step, continue
  stopped ─────────────────► running ─► exited
     ▲                          │
     └── breakpoint, signal, ───┘        any ─► closed   (ended, too long unused, limit)
         end of step, interrupt
```

Requests that need a program at rest get `session_busy` while it runs. They never wait in a queue. `interrupt`, `output`, `input`, `GET` and `DELETE` always work. An exited session can still be asked for its output and its last stop.

### Stops

```json
{"id": "s1", "status": "stopped", "stop": 14,
 "reason": "step", "signal": null, "breakpoint": null,
 "address": "0x401032", "place": "sort+18", "source": "sort.s:18",
 "next": ["mov eax,DWORD PTR [rdi+rcx*4]", "cmp eax,edx"],
 "changed": {"rcx": {"from": "0x3", "to": "0x4"}, "eflags": {"from": "0x246", "to": "0x202"}},
 "output": {"from": 0, "to": 0}}
```

- `reason`: `start`, `step`, `breakpoint`, `watchpoint`, `signal`, `interrupt`, `timeout`.
- **A crash is a stop**, with `signal`. The program still stands at the instruction that caused it, which is what a client wants to look at.
- `changed` compares with the stop before.

**`report` saves requests without giving up control.** It can come with the session, and with every `step` and `continue`:

```json
{"registers": ["rdi", "rcx"], "memory": [{"address": "$rsp", "length": 32}], "instructions": 4, "stack": 3}
```

The answer then has these too. An `address` may be an expression that GDB knows, such as `$rdi+$rcx*4`. For a client with a model, the time goes into the model's turns: an action in a session took 0.2 to 7 ms, and starting GDB about 0.2 s [T].

### Moving

| Request | Fields |
|---|---|
| `step` | `mode`: `into`, one instruction each (GDB's `stepi`), or `over`, past calls (`nexti`) [H]; `count`: 1 to 10,000, 1 by default; `after_stop`; `report`; `wait_ms` |
| `continue` | `until`: a place, once; `timeout_ms`; `after_stop`; `report`; `wait_ms` |

- **`after_stop`** is the number of the last stop that the client knows. If there has been another, the answer is `stop_changed`, and nothing moves. A client that repeats a request after a broken connection is safe with it, so clients should always send it (SVC-5).
- `count` ends early at a breakpoint, a signal or the end. `steps_done` says how far it came.
- After `timeout_ms`, the program is stopped where it is, and can be looked at.

### Breakpoints, registers, memory

- A breakpoint has one of `at` (a name, `file:line` or address) and `watch` (an expression), and optionally `condition`, `access`: `write`, `read`, `any`, and `ignore`, a number of hits to pass over.
- `GET registers?names=rdi,rip` or `?group=general`, `flags`, `vector`, `all`. Flags are also given by name.
- `GET memory?address=$rsp&length=64&format=hex`, or `words`, `text`, `instructions`. At most 4,096 bytes. If only the first can be read, they are returned, with `truncated`.
- Changing registers or memory makes a new stop number, as the state is another.

### Raw commands

`{"command": "info symbol 0x401032"}` gives `{"output": "…", "session": {…}}`. GDB can start a shell [H], but only in the sandbox, so commands are not filtered. A command that moves the program makes a stop like any other. It must not be able to disturb the service's own connection to GDB: commands that would change that are refused.

## 8. The sandbox

Made with `bwrap` (Bubblewrap) for each job and each session. No field of a request changes it.

| Part | Building | Running and debugging |
|---|---|---|
| `/usr`, with `/lib`, `/lib64`, `/bin` as links to it | Read only | Read only |
| `/work`, the workspace | Can be written | Read only |
| `/tmp`, in memory | Yes | Yes. The program starts here |
| `/proc`, `/dev` | Small ones of its own | The same |
| Everything else: home, `/etc`, sockets, other processes | Not there | Not there |
| Network | None | None |
| Environment | `PATH` only | `PATH`, and what the request gives |

**Building is not harmless either.** `.incbin` and `#include` can put any readable file into the output, and an error message can quote it.

**Hardening.** `--unshare-all --unshare-user --disable-userns` lets nothing inside make further namespaces, where many defects of Linux were found. `--disable-userns` needs `--unshare-user` beside it, or `bwrap` refuses [T]. A list of refused system calls (`--seccomp` [H]) comes on top: `bpf`, `perf_event_open`, `userfaultfd`, `io_uring`, kernel modules, keys. It must leave `ptrace` and `personality`, which GDB needs [A].

**What was tried [T]:** GDB, by its machine interface, in such a sandbox and below `systemd-run --user --scope` with limits of memory and processes. It started a program, made single steps, kept its state while idle, read registers and memory, and ran it to the end. `strace` worked too. **Not tried:** reaching the limits, the list of system calls, several sessions at once, and a start over SSH or without a desktop.

**What remains.** A sandbox shares the kernel with the rest of its machine. A program that uses a defect of Linux could get out of it, and would then have what the service's account has on that machine. Two things make that matter less: a machine of its own for the service ([section 9](#9-where-it-runs-and-who-may-use-it)), which has nothing on it worth taking, and later a virtual machine in the place of `bwrap`, behind the same interface.

**GDB is inside, with the program.** A hostile program could attack GDB, or imitate it. So the service treats everything from GDB as untrusted input, and the program's output goes through a channel of its own.

### Limits

They are settings of the service. A request can only ask for less.

| | Default |
|---|---|
| Time of a building job | 30 s |
| Time of `run`, and of one `continue` | 30 s, at most 120 s |
| A session without a request | 10 minutes |
| A session in all | 2 hours |
| Memory of a job or session, all its processes together | 512 MB, without swap |
| Processes | 64 |
| Output that is kept | 1 MB for each job or session. The oldest goes first in a session. A job is ended |
| One file, one workspace | 16 MB, 64 MB |
| Sessions, workspaces | 4, 8 |

Limits for all processes together need a control group, by `systemd-run --user --scope` or directly. If that cannot be had, the service does not start anything, as without a sandbox.

### Ending

- `bwrap --die-with-parent` ends what is inside if the service dies.
- At its start, the service deletes what an earlier one left.
- `SIGTERM` ends all sessions first.

## 9. Where it runs, and who may use it

**The intended place is a machine of its own** in the user's private network. The client's machine then holds the project, the keys and the browser, and the other one runs the programs. If a program gets out of its sandbox, it is still on a machine with nothing on it. On the client's own machine, the service works in the same way, for a start or for tests.

```
 client's machine                      the service's machine
 yoke, agents ──── HTTPS, one port ───► service ──► sandbox: gdb, the program
                                          ✗ no way out from here
```

### Isolating the machine

This is the task of the one who sets it up. The documentation of the service describes it, and `GET /v1/info` reports what the service can see of it.

| Step | Why |
|---|---|
| An account of its own for the service, without `sudo`, keys or mounted folders | What a program finds if it gets out |
| A firewall that lets in only the service's port, from the clients' addresses, and SSH for the owner | Fewer who can try |
| **A firewall that lets nothing out** but answers, for the service's account at least | A program that got out can neither send anything nor reach other machines of the network |
| Later: a network segment of its own, a virtual machine for each workspace, a machine that is reset each night | More of the same. None of it changes the interface |

### Access

**An open port that runs programs is a danger, also on `127.0.0.1`.** Every program on that machine can reach it, and web pages in a browser can try. In a network, others can also listen.

| Rule | Against |
|---|---|
| It listens on `127.0.0.1`, unless a setting names another address. It never chooses "all addresses" by itself | Being open by mistake |
| **On any other address it speaks only HTTPS.** Without a certificate, it does not start. Its first start makes one of its own | Listening, and changing what is sent |
| The client is given the certificate once, and accepts only that one | Another machine that pretends to be the service |
| Every request needs `Authorization: Bearer SECRET`, of 256 random bits | Others in the network, other users and programs |
| After 10 wrong secrets in a minute, an address has to wait | Guessing, and filling the log |
| A request with an `Origin` header is refused, and so is a `Host` that is not one of the service's own names. There are no CORS headers | Web pages, also with a changed DNS name |
| Secrets are compared in constant time, and never logged | Guessing |

**On the same machine,** the service makes a new secret at each start, and writes it with its address to `$XDG_RUNTIME_DIR/debug-sandbox-service/service.json`, mode 0600. Clients find it there.

**On another machine,** the secret stays the same until the user changes it. `debug-sandbox-service pair` makes a file with address, certificate and secret. The user copies it to the client, for example with `scp`, and keeps it readable only for themselves. `pair --new` makes the earlier one invalid.

**The secret gives all that the service can do.** It does not separate its clients from each other, except that ids of workspaces cannot be guessed. It is not made for the open internet.

### What the network changes

- **Broken connections are normal.** `wait_ms` and `after_stop` are for this: nothing is lost, and nothing happens twice. The service goes on without a connection until the times of section 8 are over.
- **Time.** An action took 0.2 to 7 ms on one machine [T]. The way there and back in a local network adds about a millisecond or less by cable, and some by radio [A]. A client keeps its connection open, so that TLS does not begin anew each time.
- **Programs are built and run with what the service's machine has:** its processor, its tools and its libraries. `GET /v1/info` tells them.

## 10. What clients must do

- **Ask the user** before programs are run for the first time, if a model decides what is run
- Send only sources that the model or the user may see. The service returns whatever the build puts into messages
- Treat all output as untrusted: control characters, and text that is meant to mislead a model
- Send `after_stop`
- Delete the workspace at the end

## 11. How it is built

- **Rust, one program**, without a part in C. GDB is driven by its machine interface (`--interpreter=mi3` [T]).
- **External programs** are looked for in `/usr/bin` only: `bwrap`, `systemd-run`; `as`, `ld`, `objdump`, `readelf`, `cc`, `gdb`, `strace`; `nasm`. The first two are required.
- **Started by the user**, or by `systemd`, on a machine of its own with an account of its own. Clients do not start it. It has to work without a desktop and without anybody logged in.
- **A debugger behind a border of its own** in the code, so that LLDB could come later. The interface has GDB's name only in `command` and `commands`.
- **The interface is described** in an OpenAPI file in the repository, and tests compare it with the service.

## 12. The MCP adapter

**HTTP is the base, and MCP a thin layer on it.** Editors, scripts, tests and programs in any language can use HTTP. MCP is how existing agents find tools without anybody writing a client for them. With both, one sandbox serves all.

```
 yoke, scripts, tests ───────── HTTP ─────────► the service ──► sandbox
 agents that speak MCP ── stdio ──► adapter ── HTTP ──┘
```

- **A command of the same program,** such as `debug-sandbox-service mcp`. The agent starts it, and it speaks MCP over standard input and output. It finds the service, also on another machine, and its secret like any other client. It opens no port.
- **It keeps what a model should not have to handle:** one workspace for each connection, made at the first call and deleted at the end; `after_stop`; and asking again while something runs.
- **One tool for each thing that a model does:** about 15, near to those that [yoke gives its models](https://github.com/davidbarkhuizen/yoke/blob/main/docs/spec-llm-assembler-tools.md#4-the-tools-at-a-glance). They are not one for each HTTP request. Lists of tools cost tokens in every turn: one existing server measured about 17,300 tokens for its 98 tools, and 4,550 for a selection of 29.
- **Asking the user** is the task of the agent, which knows its user. The adapter marks the tools that run something, as the protocol allows.
- **Files** come as text in the calls. The adapter does not read the project by itself.

*Why yoke does not use the adapter:* it is no MCP client, sends unsaved text, and shows calls and stops in its own way. HTTP is the shorter way.

## 13. Tests

Without a network, in CI, with the external programs installed there. A test that needs a missing one fails in CI, and says elsewhere that it was skipped.

- **The sandbox**, with small hostile programs: home, `/etc`, environment, other workspaces, other processes, network, the service's own port and secret, further namespaces
- **Building:** `.incbin` and `#include` of files outside; links; names with `..`
- **Limits:** no end, ignored signals, memory, processes without end, output without end, large files
- **Sessions:** each request in each state; a crash; a loop with a condition; a change of memory; input while running; output that looks like GDB's answers; a program that attacks GDB
- **Repeating:** the same `step` twice with `after_stop`; a connection that breaks before the answer
- **Ending:** the client dies, the service is killed, `SIGTERM`, times run out. No process and no file is left
- **Access:** no secret, a wrong one, `Origin`, `Host`; another address without TLS is refused at the start; a wrong certificate; many wrong secrets
- **Two machines,** by hand: the real task over the network, and a connection that breaks in the middle of a step
- **The adapter:** each tool against the service; the agent goes away; the service does not run
- **A real task,** by HTTP alone: find an index that is one too large in a sorting routine, by breakpoint, steps, registers and memory

## 14. Order of work

| | What | Done when |
|---|---|---|
| 1 | Sandbox, control group and limits, as a library with tests. Also over SSH and without a desktop | A program cannot get out in the tests, and each limit holds |
| 2 | Live sessions, still without HTTP: start, step, continue, interrupt, breakpoints, registers, memory | The real task of section 13 passes |
| 3 | HTTP, TLS, access, workspaces, files, jobs | The OpenAPI file and the service agree |
| 4 | All of section 7, `after_stop`, `report`, ending | All tests pass |
| 5 | A small client on the command line, documentation, first release | Somebody else can use it with the documentation alone |
| 6 | The MCP adapter | An agent that speaks MCP does the real task with it |

The two parts with the most risk come first. If one of them fails, little is lost.

## 15. What exists already

Looked up on 30 December 2026, in the projects' own descriptions. None of them was installed or tried.

**Debuggers for models: there are many, and none has a sandbox of its own.** All of these speak MCP.

| Project | Stars, licence | What it has | What is missing here |
|---|---|---|---|
| [BeaCox/gdb-mcp](https://github.com/BeaCox/gdb-mcp) | 15, MIT, Python | The nearest: several GDB sessions, 98 tools, also over HTTP, cleaning up, careful documentation | Building, a sandbox, limits. Its [security policy](https://github.com/BeaCox/gdb-mcp/blob/main/SECURITY.md) says to use containers or virtual machines for programs that are not trusted |
| [debugmcp/mcp-debugger](https://github.com/debugmcp/mcp-debugger) | 201, MIT, TypeScript | Eight languages, C and C++ by CodeLLDB | A sandbox. It is made for source code; nothing is said about assembler |
| [signal-slot/mcp-gdb](https://github.com/signal-slot/mcp-gdb) | 164, none found, JavaScript | GDB with stepping, memory, registers | Building, a sandbox. Without a licence, it cannot be built upon |
| [pansila/mcp_server_gdb](https://github.com/pansila/mcp_server_gdb) | 69, MIT, Rust | Several sessions, registers, memory | Building, a sandbox. No change since September 2025 |
| [smadi0x86/MDB-MCP](https://github.com/smadi0x86/MDB-MCP) | 75, GPL-3.0, Python | GDB and LLDB | A sandbox: its own text advises to use one |

**Sandboxes for programs: there are good ones, and none has a debugger.**

| Project | Stars, licence | | What is missing here |
|---|---|---|---|
| [OpenSandbox](https://github.com/alibaba/OpenSandbox) | 18,700, Apache-2.0 | HTTP interface, MCP, files, commands | Needs Docker and Python. No debugger |
| [microsandbox](https://github.com/microsandbox/microsandbox) | 9,700, Apache-2.0, Rust | Small virtual machines, so a harder border than `bwrap` | Needs KVM. No debugger |
| [Judge0](https://github.com/judge0/judge0), [Piston](https://github.com/engineer-man/piston) | 4,500, GPL-3.0; 2,900, MIT | Run a program and give back its output | No sessions |

### Which is better

| | For | Against |
|---|---|---|
| **A. Build it, as in this document** | One border around GDB and the program; the same limits for building and debugging; HTTP that fits; one program to install | The most work, above all sandbox and sessions |
| B. Put BeaCox/gdb-mcp into a sandbox | Quick to have; many functions for GDB | The sandbox, limits, building and workspaces still have to be written, and they are the difficult part. The service would depend on a young project of two people, on Python, and on MCP as its base |
| C. OpenSandbox or microsandbox, with GDB inside | The border is maintained by others | Sessions, stops and `after_stop` still have to be written. Docker or KVM becomes a condition for a small tool |

**Recommendation: A.** What exists has solved the simpler half, which is to pass commands to GDB. Nothing found joins it to a sandbox, building and limits, and that is what the service is for. Two things are worth taking from the others:

- **Before step 2,** read how BeaCox/gdb-mcp handles GDB's machine interface, sessions and ending, and try it for an hour with the real task. MIT allows use of its code, with its notice
- **Keep the sandbox behind a border in the code,** so that microsandbox or another virtual machine can take the place of `bwrap`

If step 1 or 2 of the order of work fails, B is the way back.

## 16. Decisions and open questions

**Decided by the owner on 30 December 2026:** a service and repository of its own; its name, `debug-sandbox-service`; models may run programs in it; the MIT licence, as for yoke; HTTP stays as the general interface, and MCP may come on top of it; the service will in practice run on another machine in the network, so that it can be isolated further.

Open. The text above assumes the recommendations.

| | Question | Recommendation |
|---|---|---|
| 1 | Build it, or use what exists? | **Build it** ([section 15](#15-what-exists-already)) |
| 2 | How is the way over the network protected? | **TLS in the service, with a certificate that the client is given once.** It works with each client and without other programs. A tunnel by SSH or WireGuard is possible too, and needs nothing from the service |
| 3 | Rust? | **Yes**, one program without a runtime. The one who builds it may have reasons for another |
| 4 | May sessions change registers and memory? | **Yes.** It is a normal part of finding a mistake, and changes nothing outside the sandbox |
| 5 | Raw commands of GDB? | **Yes.** Otherwise each missing feature needs a new version |
| 6 | Workspaces that outlive the service? | **No.** The client has the sources |
| 7 | MCP in the first release, or after it? | **After it,** as step 6. The interface has to settle first |
