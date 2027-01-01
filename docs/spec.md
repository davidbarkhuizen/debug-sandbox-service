# debug-sandbox-service: specification

A service to build, run and debug programs in a sandbox, over HTTP and later as an MCP server. Below, it is called **the service**.

Proposed on 30 December 2026, approved in general by the owner, and revised after an independent review on the same day. Revised again on 31 December 2026 after a second review: it now has the common interface for tool servers, in place of one of its own ([section 16](#16-decisions-and-open-questions)). Corrected on 1 January 2027, when the work was planned. The needs behind it came from [yoke](https://github.com/davidbarkhuizen/yoke), an LLM-integrated work environment for the terminal, which is its first client. It can be read without knowing yoke. The 15 tools for assembler and C are described in [a document of their own](tools.md), and [those for Python](python.md) too.

**What is built, and what is not.** This document describes the whole. What is missing is marked **not built yet**, and all else is there.

| Built | Not built yet |
|---|---|
| The sandbox, its limits, and the list of refused system calls | Sessions of a debugger, with GDB or for Python |
| The common interface: access, contexts, repeating, stopping | The box `assembler`: building, looking at files, running with `strace` |
| [6 tools for Python](python.md): files, checking, running, tests, packages | The adapter for MCP |
| The units, and the connection from another machine | |

**How a claim is known:** **[T]** was tried on one x86-64 machine with Ubuntu 26.04, with small programs. **[H]** was read in the help text of a program. **[V]** was read in a manual or in the documentation of Linux. **[A]** is assumed. All examples are made up to show the form.

## 1. Purpose

A program with a language model in it, or a person's own tool, wants to build a native program, run it, and look at it closely while it runs. The service does this for them, in a sandbox: over HTTP for any program, and by the Model Context Protocol (MCP) for the agents that speak it.

- **A live debugger is the centre of it** (not built yet). A client starts a program under a debugger, stops it, looks at registers and memory, decides, and goes on from there, over as many calls as it needs. The state is kept between them.
- **Fine control.** One call does one thing: one instruction, one region of memory, one breakpoint. A competent model decides after each look. Running a whole script again from the start for each question would repeat work, and would lose a state that took long to reach or does not come twice.
- **Untrusted programs.** What is built and run was often written by a model a moment ago. Nobody has checked it.

**Why a service of its own, and not a part of a client**

| Reason | |
|---|---|
| Lifetime | A session lives longer than any call. It has to be timed, limited and cleaned up, also if the client crashes |
| Safety | The part that runs hostile code is small, separate, and can be examined by itself. It never holds a client's keys or files |
| Use | Any client can use it, and any language that makes native programs |
| Tests | It can be tested by itself, without an editor or a model |

**It does not know** what a model or a dialog is, asks nobody for permission, and does not see a client's project. Asking the user is the client's task ([section 10](#10-what-clients-must-do)).

## 2. Scope

**Version 1.** The first release, 0.1.0, has less: what [is built](#debug-sandbox-service-specification).

- Linux on x86-64; programs for x86-64
- Checking, running and testing Python programs
- Building from assembler (GNU, NASM) and C: not built yet
- Running, with input, output and a time limit. Not built yet: programs that were built here, and a list of system calls
- The [common interface for tool servers](https://github.com/davidbarkhuizen/yoke/blob/main/docs/spec-tool-servers.md), and no other
- Live debugging with GDB: not built yet
- Looking at files: disassembly, headers, symbols: not built yet
- Running on the client's machine, or on another one in the same private network ([section 9](#9-where-it-runs-and-who-may-use-it))

**Planned for, but not in version 1:** an adapter for MCP ([section 12](#12-the-mcp-adapter)); a debugger for Python; other languages (Rust, C++), 32-bit programs, profiling (`perf`), memory checking (Valgrind).

**Left out of version 1, and possible later:** a second interface with workspaces, jobs and sessions as resources; folders of includes; a terminal for the program; several sessions in one context.

**Not included:** attaching to processes that the service did not start; Windows; use by several users; access from the internet; images or containers of the client's choice; a network for the programs.

## 3. Requirements

[What tests each of them](checks.md) is in a document of its own. The Python tools have [further ones](python.md#requirements).

| ID | Requirement | State |
|---|---|---|
| SVC-1 | A client can build, run and debug a program with nothing but HTTP and JSON | For Python, but for debugging |
| SVC-2 | A debugger session keeps its state between calls, until the client ends it or it has not been used for a set time | Not built yet |
| SVC-3 | Each action of the debugger is a call of its own: start, step, continue, registers, memory, and any command of GDB. A call that takes long can be stopped | Not built yet, but for stopping a call |
| SVC-4 | Each stop says where the program is, why it stopped and what changed. A client can ask for more in the same call | Not built yet |
| SVC-5 | A repeated or late call never does its work twice, also if the service was started anew in between | Built |
| SVC-6 | Everything that a client causes to start runs in a sandbox: no network, no files of the user, no environment of the user. Without a working sandbox, nothing is started | Built |
| SVC-7 | Time, memory, processes, files and output are limited, for each context and for all together. The client is told which limit was reached | Built, but for sessions |
| SVC-8 | Nothing survives its owner: ending a session, a context or the service ends all processes below it and deletes their files | Built, but for sessions |
| SVC-9 | Only a client with the secret can use the service, and no web page can | Built |
| SVC-10 | An answer has the same form each time. What was cut off is marked | Built |
| SVC-11 | A missing external program is named, and the rest goes on working. The service installs nothing | Built |
| SVC-12 | The service writes neither sources, nor input or output of programs, to its log | Built |
| SVC-13 | All that the service can do is there over HTTP. The MCP adapter only translates, and can do nothing that a client of the HTTP interface cannot | Built. The adapter is not |
| SVC-14 | The service can run on another machine than its clients. Then everything between them is encrypted, and each side can tell that the other is the right one, by certificates of SSH | Built |
| SVC-15 | The service has the common interface for tool servers. A client that knows it needs no code for this service | Built |

## 4. Terms

| Term | Meaning |
|---|---|
| **Context** | All that belongs to one dialog of a client: a program folder, and later a build folder and at most one session. Contexts cannot see each other |
| **Build folder** | The files that were built in a context. Not built yet |
| **Program folder** | The files of a [Python program](python.md) in a context, with the paths that they have in the client's workspace |
| **Job** | A program that runs to its end: Python with the client's program, and later an assembler, a linker, or what they have built |
| **Session** | A live debugger with one program. Not built yet |
| **Stop** | A moment at which the program of a session stands still. Not built yet |

```
service ── context ─┬─ program folder
                    ├─ build folder (not built yet)
                    ├─ a job        (check, run, test; later also build, look at a file)
                    └─ a session    (live debugger: not built yet)
```

## 5. The interface

The service has the [common interface for tool servers](https://github.com/davidbarkhuizen/yoke/blob/main/docs/spec-tool-servers.md), version 1. Its rules hold here, and are not repeated: how a server is found, access, `info`, calls, errors, contexts, repeating and stopping. This is all of it:

| Request | |
|---|---|
| `GET /v1/info` | The box [`python`](python.md), with 6 tools, `"context": true`, and `problems`. Not built yet: the box `assembler`, with [15 tools](tools.md) |
| `PUT /v1/contexts/{context}` | Makes a context, with an empty program folder |
| `POST /v1/tools/{tool}` | Calls a tool |
| `POST /v1/contexts/{context}/stop` | Stops a call that is running |
| `DELETE /v1/contexts/{context}` | Ends all that runs in a context, and deletes its files |

What is particular to this service:

- **A call without its context does nothing.** After a restart, or when a context has ended, the answer is `no_such_context`. The service never makes a context by itself. Otherwise it would seem to a model that its files had vanished, and a repeated call could run a second time (SVC-5).
- **One call at a time** for each context. A second one gets `busy`, unless it has the same `request_id`: then it waits for the first answer.
- **A broken connection means nothing:** the work goes on, and the answer is kept for the repeat. Only `stop` stops it, and the end of the context.
- **What is remembered.** The last answer of a context is kept as long as the context. Earlier ones are kept for 5 minutes, but at most 8 MB of them together. If an answer is not there any more, a repeat gets 422 `answer_lost`, and nothing is done again. That a call came is remembered longer: for the last 100,000 calls and stops of a context. If there are more within 5 minutes, the next one gets `busy`.
- **The same `request_id`** with another tool or other arguments is `invalid_request`.
- **`stop`** ends a job, with all its processes, at once. The call that was running is answered with 422 `stopped`, as the common interface wants it. Not built yet: the program of a session is stopped where it is, and the session stays. What the program did until then is seen by the next call, as `inspect_registers_state` says where it stands. For a call that is over, `stop` does nothing. If it arrives before its call, that call is not carried out.
- **`DELETE`** during a call ends that too, and it is answered with `stopped`. The answer to `DELETE` comes when the files are deleted. From the moment that a context ends, no call begins in it, also one that came just before: that gets `no_such_context`.
- **If a call does not end within 5 seconds** after `stop` or `DELETE`, those are answered with 504 `timeout`. It ends later. Until then, after `stop`, its context is `busy`. After `DELETE`, the context is gone at once, and its files are deleted when the call has ended.
- **`email`** is not used, and is not an error.
- **Each connection is for one request.** The service closes it after the answer. So no client sends a call on one that is just being closed, and then does not know whether the call arrived.
- **Further errors:** 404 `not_found` and 405 `wrong_method` for other paths and methods, and 408 `timeout` for a request that did not arrive in time.
- **`problems`** names missing programs of `/usr/bin` with the tools that need them (a missing package of Python is named by the call that needs it), a sandbox that does not work, handlers for crashes that are on, `ptrace_scope` 0 (which matters only for a debugger), and a machine that is too small for the limits. The service looks at its start, before clients can find it, and then every 5 minutes: clients ask often, and looking starts a program in a sandbox. There are at most 10, of 200 characters, the worst first. Why there is no sandbox is in the log.

**A failure of the client's program is no error of the service.** A test that fails, a program that crashes and one that runs out of time are results, with status 200.

## 6. Building and running

### The service as a starter

From outside `bwrap`, a crash by signal 11 and a program that calls `exit(139)` look the same, and a program that is not there looks like one that ended with 1 [T]. So a small starter runs inside: the service's own binary, bound read only. It starts the program and reports how it really ended, or why it did not start. It is a copy that can be run and not read, as the binary has paths of the machine where it was built.

**The report can be attacked.** With a pipe, a program wrote a false report into it, through `/proc` [T]. So:

- **All channels out of the sandbox that have to be trusted are pairs of sockets:** that of the starter, and later those of GDB and of `strace`. They are closed in the program that is started. The file that was built, and the list of files that a program left, come by a pipe that only the starter has
- **Not built yet: `strace` writes to its standard error, and that is the socket.** With `-o`, it cannot write to one: `No such device or address` [T]. A shell between `strace` and the program gives the program its own output. The calls of that shell, before the second `execve`, are left out. The service reads the socket all the time: if nobody reads, `strace` and the program stand still [T]
- The starter is closed to the other processes of the sandbox (`PR_SET_DUMPABLE` 0): its open files, its memory and its environment cannot be read [T]. The program is in a group of processes of its own, so that a signal to that group does not reach the starter
- **What the tests of a Python program tell** ([`run_pytest`](python.md#run_pytest)) comes by a pipe, which takes the place of their standard input. Who tells it is in one process with the program, so nothing could protect it, and nothing is built on it
- The service takes reports only from the starter, each kind once, and treats them as untrusted, as all that comes from inside. Each has at most 64 bytes and one of a few forms. All else counts as `starter_lost`
- Once the program is over, the service ends the sandbox. So a child that holds the output open does not hold up the answer [T]
- A program can still end the starter. Then the result says `starter_lost`, and not that all went well

### How building works

**No tool builds anything yet.** The sandbox can do steps 2 and 3, and `tests/output.rs` tries them, also with the hostile builders below. Steps 1 and 4 belong to the tools.

| Step | |
|---|---|
| 1 | The service makes a new folder with the source and its includes, which the sandbox sees as `/src`, read only. The build folder is `/work`, read only too |
| 2 | The assembler, compiler or linker writes to `/out`, which is in memory and has a size |
| 3 | If it has ended with 0, **the starter** ends all else in the sandbox, and waits until nothing is left that could change the output. Then it opens the output that was named, without following a link and without waiting. It must be a regular file with at most 16 MB. The starter sends its content to the service by a pipe of its own, and then says how long it was. If that is not so, the result is `starter_lost` |
| 4 | The service writes what it received to a new file in the build folder, which takes the place of an old one in one step |

**The service never opens a file that was made in the sandbox.** What runs in a build can put a link to a file outside in the place of the output, or a pipe that never ends. In a trial, `gcc -wrapper` ran a script that did so, and **whoever read that file from outside got the content of a file outside** [T]. Inside, such a link leads nowhere [T].

**Building is running hostile code,** and is held only by the sandbox: `.incbin` and `#include` can put any readable file into the output, an error message can quote it, `@file` gets round any check of `flags`, and `-wrapper` makes `gcc` run any program [T]. That some flags are refused is for clarity, and is no protection.

## 7. Sessions

**Not built yet,** all of this section. What is marked [T] was tried by hand with GDB, and not with the service.

### States

```
            step, continue, command
  stopped ─────────────────────────► running ─► exited
     ▲                                 │
     └── breakpoint, signal, time ─────┘          any ─► closed
         over, end of step, stop
```

A session is closed with a reason: closed by the client, replaced by another, not used, open for too long, a limit, `debugger_lost`, or `not_stoppable`. Later calls get `invalid_session` with it. If the program used up its memory, only the program is ended, and GDB lives on [T]: the session has then exited, and the result names the limit.

### Threads, and stopping

**GDB runs with `mi-async on` and `non-stop off`.** So a stop holds for all threads. With `non-stop on`, only the thread at the breakpoint stopped. Another one went on, and its registers could not be read [T].

**To stop a program, the service sends `SIGSTOP` to it from outside,** with `handle SIGSTOP stop print nopass` in GDB. `-exec-interrupt` did not stop a program that blocks its signals. `SIGSTOP` stopped it with both of its threads, their registers could be read, and it went on and could be stopped again [T]. If a time was over, the reason of such a stop is `timeout`, and not `signal`. If no stop comes within 2 seconds, the session is closed as `not_stoppable`.

**While it is stopped, everything of the session stands still.** GDB stops only the program itself: a child made by `fork` ran on [T]. So the service freezes the control group of the program between calls, without GDB:

- Below the group of the session, on which the limits are, there are two: one for GDB, and one for the program. Otherwise GDB would freeze too
- The service moves the program into its group at its first stop, by its number outside. If a raw `run` starts another, that is moved as well
- Registers and memory can be read and changed while it is frozen [T]. A step gives no answer until the group is thawed [T], so the service thaws it before each step, each `continue`, and **each raw command**, as nobody knows beforehand whether that one moves the program. A step with thaw and freeze took 2.2 ms [T]

### Steps

The service makes each of `count` steps by itself, as GDB does not say how many of several it made.

### Input and output of the program

They are pipes. The C library then holds output back until it has enough: at a breakpoint after `printf("Name: ")`, the text had not arrived [T]. The description of the tool says so.

**The program must not get GDB's own channel.** Started by GDB without its shell, it wrote into that [T]. With the shell, `$HOME` in an argument was replaced [T]. So:

- **The shell is on** (`startup-with-shell on`), and GDB's `exec-wrapper` has redirections in it, which give the program its own input and output and close GDB's channel. With the shell off, GDB ignores `exec-wrapper` [T]
- **Each argument is in single quotes.** `$HOME`, double spaces and a quote then arrived exactly as they were given [T]
- Still to be tried, as the first thing of step 4 of [the order of work](#14-order-of-work): input, closing of all other files, line ends in arguments, and the variables `LINES` and `COLUMNS`, which GDB adds [A]

### Raw commands

GDB can start a shell [H], but only in the sandbox, so commands are not filtered. A command that moves the program makes a stop like any other.

**A command can break the service's connection to GDB, or take the program away,** and no filter could prevent that: `python`, `source` and `define` lead to every setting, and after `detach` the process was free of GDB [T]. So after each raw command, the service looks at what GDB has. If it does not answer as it should, or does not have exactly the one program, the session is closed as `debugger_lost`, and all of its processes are ended.

### Looking without running

`inspect_registers_state` and `dump_memory_region` have no `runs`, so a client does not ask its user before them. **So they must start nothing, and change nothing.** An expression of GDB can do both. `print f()` calls a function of the program, and this was tried with GDB 17.1, in the sandbox [T]:

| With `may-call-functions off` | |
|---|---|
| `f()`, a call by a pointer, an indirect function, a text such as `"abc"` (GDB asks the program for memory) | Refused. Nothing ran |
| `$_shell("/work/evil")` | **Ran.** It is a function of GDB, and not of the program. It can start any program of the build folder |
| `total=99`, `total++`, `$rax=5` | Changed memory and registers. `may-write-memory off` and `may-write-registers off` refuse that |
| `break … if f()` | Accepted. The setting is asked only when the condition is tested |

So that setting alone is not enough. There are two protections. The first stops all of the above, and the second stands behind it for all but `$_shell`:

1. **The service reads the expression first,** and GDB gets only what fits this form: terms with `+`, `-` or `*` between them. A term is a whole number, a register such as `$rsp`, a name, or `&` and a name. There are no brackets, quotes, `=` or line ends, and no other names with `$`. So there is no way to write a call, a change, or a second command. All else is `invalid_request`, and the message names `run_gdb_command`
2. **GDB gets `may-call-functions`, `may-write-memory` and `may-write-registers` `off`** before such a look, and `on` after it. They are set each time, as a raw command can change them. Left `off`, a condition with a call in it would stop the program with an error [T]. If one of them cannot be set, the look is not carried out

Names of registers are compared with those that GDB has, and never reach it as an expression. `report_registers` and `report_memory` follow the same rules, although their tools have `runs`.

### What is fast

An action in a session took 0.2 to 7 ms, and starting GDB about 0.2 s [T]. For a client with a model, the time goes into the model's turns. So `report_registers`, `report_memory` and `count` save calls, without giving up control.

## 8. The sandbox

Made with `bwrap` (Bubblewrap) for each job, and later for each session. No argument of a call changes it.

**The two columns:** no tool uses the first one yet, as [nothing is built](#how-building-works). `check_python_code` and `list_python_packages` have the last one as it is, with the program folder as `/work`.

**A Python program,** also one under test, has the same as the last column, with three differences:

- **`/work` is its program folder, with a layer in memory over it** (`--overlay-src`, `--tmp-overlay`), and it starts there. It can change each file, and the service's own stay as they are. What it writes counts for its memory, and is gone at its end [T]
- **If its time is over, it gets `SIGABRT`,** and has 1 s to say where it is. The service asks the starter for it, which answers when it passes the signal on. So a program that ended by itself just before keeps its own end. At the end, all is ended by its control group, whatever it ignores [T]
- **The starter lists the files that are new or changed,** when nothing else runs in the sandbox any more. It knows them by the time of their last change (`ctime`), which a program cannot set. It looks at 10,000 entries at most

| Part | Building | Running and debugging |
|---|---|---|
| `/usr`, with `/lib`, `/lib64`, `/bin` as links to it | Read only | Read only |
| `/work`, the build folder | Read only | Read only |
| `/src`, the source and its includes | Read only | Not there |
| `/out`, in memory, new for each job, 64 MB (`--size 64000000 --tmpfs /out`) | Can be written | Not there |
| `/starter`, a copy of the service's own binary | Can be run, and not read | The same |
| `/tmp`, in memory, 64 MB | Yes | Yes. The program starts here |
| `/proc`, `/dev` | Small ones of its own. In `/dev`, only `/dev/shm` can be written, and has 64 MB. In `/proc`, 11 files cannot be read, as they tell of the machine or of the account's keys: `cmdline`, `diskstats`, `interrupts`, `iomem`, `ioports`, `kallsyms`, `key-users`, `keys`, `modules`, `partitions`, `swaps` [T] | The same |
| `/etc/alternatives` | Read only: `cc` is a link to it, and does not run without [T] | The same |
| Everything else: home, `/etc`, sockets, other processes | Not there | Not there |
| Network | None | None |
| Name of the machine | `sandbox`. Otherwise a program reads the real one [T] | The same |
| Environment | `PATH` only | `PATH`, and what the call gives |
| `/` itself | Read only (`--remount-ro /`): otherwise it can be written, in memory [T] | The same |

**`/out` is in memory for a reason.** A limit for one file does not limit how many there are: with a limit of 2 MB for a file, 40 files of 1 MB were written [T]. On a disk, a hostile build could fill it. A size on a folder in memory stopped the same writing [T], and it counts for the memory of the job. How an output gets out is in [section 6](#how-building-works).

**The service's own files** are in a folder that no sandbox can write to: a new one at each start, in `/var/tmp` for a unit of the user, and in `/var/cache/debug-sandbox-service` for the unit of the system. *Why not `$XDG_RUNTIME_DIR`:* it is in memory, and if it is full, the user's desktop suffers. In `/var/tmp`, others can write too, so the name of the folder has 128 random bits, its mode is 0700, and the service looks at owner and mode before it uses it. The service keeps it locked as long as it runs. That also keeps `systemd-tmpfiles` from deleting it as old [T]. It opens them without following links and without leaving the folder (`openat2` with `RESOLVE_BENEATH` and `RESOLVE_NO_SYMLINKS`).

**Hardening.** `--unshare-all --unshare-user --disable-userns` lets nothing inside make further namespaces, where many defects of Linux were found. `--disable-userns` needs `--unshare-user` beside it, or `bwrap` refuses [T]. A list of refused system calls comes on top (below). `--new-session` keeps a program from the terminal in which the service was started. The arguments of `bwrap` are passed by `--args`, or a program can read them in `/proc/1/cmdline`, with paths of the machine [T]. `bwrap` itself gets an empty environment: `--clearenv` is only for the program, and in `/proc/1/environ` that of the service could still be read [T]. Files that whoever started the service left open would get into each sandbox [T], so the service marks all of them before each start. Some paths are still in `mountinfo`, so none of them may have the name of a user: the service's own binary gets into the sandbox as a copy (`--file`), and not by its path, and the folders of the service are not in a home (below).

**Refused system calls.** `bwrap` sets the list (`--seccomp`) before it starts anything inside, and nobody inside can take it away. It names what is refused, and lets all else through. The border are the namespaces. The list keeps programs from parts of Linux that had many defects, and that they do not need here. Each row is tried [T]:

| Refused | What the program sees |
|---|---|
| `bpf`, `perf_event_open`, `userfaultfd`, `io_uring_setup`, `io_uring_enter`, `io_uring_register` | The error `ENOSYS`, as if Linux did not have the call. Libraries then take another way |
| The keys of the account: `add_key`, `request_key`, `keyctl` | `ENOSYS` |
| `pidfd_getfd`, which takes an open file from another process; `open_by_handle_at`; `fanotify_init`; `modify_ldt`; `syslog` | `ENOSYS` |
| A new kernel or parts of one: `init_module`, `finit_module`, `delete_module`, `kexec_load`, `kexec_file_load` | `ENOSYS` |
| Sockets of another kind than `AF_UNIX`, `AF_INET` and `AF_INET6`. Others, such as `AF_VSOCK`, are not held by a network of its own. So a program cannot list its network devices either (`AF_NETLINK`) | `EAFNOSUPPORT` |
| Changing the limit for core files, by `setrlimit` or `prlimit64`. Reading it works | `EPERM` |
| **Every** call by the 32-bit way (`int 0x80`) or by x32, as their numbers mean other calls | The signal `SIGSYS`. One that catches it goes on, but the call was not made |

**What works with it [T]:** GDB with breakpoints, watchpoints and single steps; `strace`; `cc`, `as`, `ld`, `nasm` and `objdump`; and ordinary Python: threads, `subprocess`, `multiprocessing` with `fork`, `spawn` and `forkserver`, shared memory, sockets within the sandbox, `asyncio`, `sqlite3`, and a memory map of 4 GB of which hardly any is used. `ptrace` and `personality` are left, as GDB needs them.

**`int 0x80` is a frequent mistake of models** in 64-bit code. If the program just disappeared, nobody would know why. So it is refused with `SECCOMP_RET_TRAP`: the program gets the signal `SIGSYS`, and the result says `int 0x80 is not allowed here: use syscall`. A program can also send itself that signal, and then the result says the same. **In a debugger, the program then stands after the instruction,** and not at it. The address in `$_siginfo` is that one too [T]. Not built yet: the instruction has 2 bytes, so the service names the address 2 before it in `notes`.

**What was tried by hand [T]:** GDB, by its machine interface, in such a sandbox, with the list of system calls and in control groups with limits of memory. It started a program, made single steps, kept its state while idle, read registers and memory, and ran it to the end. **Not tried:** Ubuntu 24.04. Floods of processes, and the unit of the system for an account without a login, are tried in CI by now (`tests/limits.rs`, `systemd/test.sh`).

**What remains.** A sandbox shares the kernel with the rest of its machine. A program that uses a defect of Linux could get out of it, and would then have what the service's account has on that machine. Two things make that matter less: a machine of its own for the service ([section 9](#9-where-it-runs-and-who-may-use-it)), which has nothing on it worth taking, and later a virtual machine in the place of `bwrap`, behind the same interface.

**GDB will be inside, with the program** (not built yet). A hostile program could attack GDB, or imitate it. So the service treats everything from GDB as untrusted input, and the program's output goes through a channel of its own. That is not enough: **with pipes, the program opened GDB's output by `/proc`, and wrote a false stop into it. With a pair of sockets, it could not** [T]. So GDB gets sockets, as the starter has them and `strace` will ([section 6](#the-service-as-a-starter)). The service also needs `kernel.yama.ptrace_scope` of at least 1, or a program could change GDB's memory [A], and `info` reports it. A program can still end GDB. That is a session closed as `debugger_lost`.

Not built yet: GDB starts with `-nx`, `auto-load off` and `debuginfod enabled off`.

**Handlers for crashes** run outside the sandbox. On Ubuntu, `apport` gets each program that crashes [T], and might keep its memory. The guide for setting up turns that off, and `info` warns if it is on.

**As a second protection, the starter limits core files to 1 byte.** With exactly that limit, the kernel starts no handler [T: with `systemd-coredump`, whose journal had no entry, and had one for the same crash outside]. **That holds only for a program that leaves the limit alone.** One that set it to 0 got the handler [T]. So the limit is set before `bwrap` starts, and changing it is refused. A program that tries still starts no handler [T].

**Not certain:** the test of this failed once in CI, of about 90 runs, and its message was lost. It is not known whether an entry in the journal came late, or whether the handler ran although the limit was 1.

### Limits

They are fixed in the source, and no setting changes them yet. A call can set only the time, up to its limit.

| | |
|---|---|
| Time of `run_python` | 30 s, at most 120 s |
| Time of `run_pytest` | 60 s, at most 120 s, for all tests together |
| Time of `check_python_code` | 30 s |
| Not built yet: time of a building job | 30 s |
| Not built yet: time of `execute_binary`, and of one `continue_execution` | 30 s, at most 120 s |
| Not built yet: time of a step, and of a raw command | 10 s |
| A context without a call | 2 hours, as a user may read for long. It stands still and costs little |
| Not built yet: a session in all | 8 hours |
| Memory of a job or session, all its processes together | 512 MB, without swap |
| Processor, for a job or session | 2 cores, by `cpu.max` |
| Processes | 64. More cannot be started: `fork` fails, and the program goes on [V] |
| Output that is kept | 1 MB for each job or session, output and errors together. A job that writes more is ended. Not built yet: in a session, the oldest goes first. The answer has at most 1,000,000 characters as JSON, in which a control character takes 6. What is over that is cut, and `notes` says so |
| One file, one program folder, and later one build folder | 16 MB, 64 MB and 500 files |
| What a client sends | 24 MB for a whole request, with at most 10,000 values, as each takes much more memory than its text. More is `too_large`. Not built yet: 1 MB for a source, and 16 MB for one included file |
| Headers of a request | 16 KB, within 5 s |
| The whole request | Within 60 s. At most 4 calls are read at once, and others wait. Requests to make, stop or end have at most 1,000 bytes, and do not wait for these |
| Requests of all calls that run, together | 64 MB, as they hold their sources until they end, also if the client is gone. A call that has no room is `busy`, and was not carried out. A call that only repeats another needs no room |
| Connections at once | 200. Others wait |
| An answer | 5 MB. A tool has to keep to 1,000,000 characters itself, so a larger one is a mistake of the service: `internal` |
| Connections with a call at once, from its arrival until its answer is sent | 16. So no more than 80 MB of answers can be on their way to clients that do not take them. Others wait for 60 s, and then get `busy`. If such a call was carried out before, its answer is still there for the next repeat |
| Contexts and jobs at once | 8 and 4. Not built yet: 4 sessions |
| All together | Memory and processor of all jobs and sessions, three quarters of what the machine has. The service itself is in another group, with a higher `cpu.weight`, so that it can always answer |

**Which limit was reached** is said in two ways. If the program was ended for it, `ended` is `limit`, and `limit` names it. If the program went on, `ended` says how it really ended, and `notes` names the limit. That is so for processes, and for a file that is too large if the program ignores the signal: then the write fails, and nobody but the program sees it.

- **Memory** is known from `memory.events`, and **processes** from `pids.events` of the group [T]. If only a child was ended for its memory, the program went on, and `notes` names the limit
- **A file:** the starter sets `RLIMIT_FSIZE` to 16 MB, which no program can raise again [T]. One that goes on writing is ended by the signal `SIGXFSZ`. A program can send that signal to itself, and then the limit is named as well. If a child wrote the file, as the linker below `cc`, only its own message tells
- **Output:** the service ends the program when more than 1 MB has come. One that ended by itself just before that was seen keeps its own end, and `notes` names the limit

**If there is no room for a context,** the one that was not used for the longest time is ended, if that is 10 minutes or more. Its next call gets `no_such_context`. Otherwise a client that crashed would block the next one for 2 hours. One with a running call is never ended for this or for its age, and its time counts from the end of the call. If there is none to end, the answer is `busy`. **If there is no room for a session** (not built yet), the same rule ends only a session: its context and build folder stay, and its next call gets `invalid_session`. If there is none to end, the answer is `busy`. It is also `busy`, at once, if 4 jobs are running.

**Limits for all processes of a job or session together need a control group.** The service makes them itself, below one that `systemd` hands to it (`Delegate=yes`). It has to be in a group of its own below that one (`DelegateSubgroup=`), or it cannot pass on the limits [T]. This works in a unit of the user and in one of the system [T]. Nor may it write the limits of the unit's own group, which belong to `systemd` [V]. So the limits for all together are on a group `work` below it:

```
the unit
├─ service             the service itself
└─ work                limits for all together
   ├─ 0, 1, 2 …        limits of one job
   └─ session-…        limits of one session: not built yet
      ├─ debugger
      └─ program       can be frozen
```

Groups below a unit of the user worked, with limits of memory and processes, and with `cgroup.kill` to end all at once [T]. `memory.events` tells that memory was the reason, which nothing else does [T].

- **The service goes into the group first, and then becomes `bwrap`,** by its hidden command `enter`. So nothing of a sandbox runs outside its group
- **Each limit is read back.** One that cannot be written, or that the kernel does not give back as it was written, is an error, and nothing starts
- **`memory.swap.max` is 0.** With `memory.max` alone, a program goes on into swap
- **What is in `/tmp`, `/dev/shm` and `/out` counts** for the memory of the job [T]
- **If memory runs out, the program and its children go first,** and not the starter (`oom_score_adj`). They have that from their start: when it was set a moment later, children did not have it, and the kernel ended their parent in place of them [T]
- `pids.max` is 67: 64 for the program, and 3 for `bwrap` and the starter

`systemd-run --user --scope` is no way for a machine without a login: it fails there, as there is no session [T]. If no control group can be had, the service does not start anything, as without a sandbox.

### Ending

- `bwrap --die-with-parent` ends what is inside if the service dies. **It follows the thread that started it, and not the process:** when that thread ended, the sandbox was killed although the process went on [T]. So one thread starts all sandboxes, and lives as long as the service. `bwrap` begins to follow it only a moment after its start: one that lost its parent before that ran on [T]. The control group ends that one too.
- **A sandbox is ended by `cgroup.kill`,** again and again until the kernel counts nobody in the group (`populated 0` in `cgroup.events`). That the group can be deleted says too little: it could be while its last processes were still ending [T]. A frozen group can be ended as well [T].
- **A process that the kernel cannot end now holds up nobody.** The answer waits for it at most 2 seconds. Then the thread that starts sandboxes tries again every 20 ms, between its other work.
- At its start, the service first ends what an earlier one left in `work`. Then nobody uses the old folders any more [T: a service was killed by `SIGKILL` while jobs ran].
- After that, it deletes the folders that earlier ones left. Each must have such a name, belong to this account alone, have the mark of a service in it, and not be locked. So the folder of another service that runs is left alone. Links are deleted, and not what they lead to. Folders in it are deleted only if their path is one that a client can give, and if they are for this account alone. What no service makes stays.
- `SIGTERM` and `SIGINT` end all contexts first, then the group `work` and the folder are deleted, and the service ends with 0 [T].

## 9. Where it runs, and who may use it

**The intended place is a machine of its own** in the user's private network. The client's machine then holds the project, the keys and the browser, and the other one runs the programs. If a program gets out of its sandbox, it is still on a machine with nothing on it. On the client's own machine, the service works in the same way, for a start or for tests.

```
 client's machine                      the service's machine
 yoke, agents ──── SSH, certificate ──► service ──► sandbox: the program
                                          ✗ no way out from here
```

### Isolating the machine

This is the task of the one who sets it up. The documentation of the service describes it, and `problems` in `GET /v1/info` reports what the service can see of it.

| Step | Why |
|---|---|
| **Ubuntu 26.04** | It has the AppArmor profile that `bwrap` needs. By reports, 24.04 needs a step more |
| An account of its own for the service, without `sudo`, keys or mounted folders | What a program finds if it gets out |
| A firewall that lets in only SSH, from the clients' addresses | Fewer who can try |
| **A firewall that lets nothing out** but answers, for the service's account at least | A program that got out can neither send anything nor reach other machines of the network |
| Later: a network segment of its own, a virtual machine for each context, a machine that is reset each night | More of the same. None of it changes the interface |

### Access

**An open port that runs programs is a danger, also on `127.0.0.1`.** Every program on that machine can reach it, and web pages in a browser can try. In a network, others can also listen. The rules of the common interface stand against that: a secret in each request, no `Origin`, and a `Host` that is `127.0.0.1` or `localhost`. Further:

| Rule | Against |
|---|---|
| **It listens only on `127.0.0.1`,** port 7391 unless set otherwise. No setting opens it to the network | Being open by mistake, listening, and changing what is sent |
| From another machine, the only way is **SSH, and the client logs in with an SSH certificate.** No password, and no key without a certificate | Others in the network |
| The client knows the machine by a certificate too, that of its SSH server | Another machine that pretends to be the service |
| A `Host` is needed once, and the secret once. A host in the first line of a request, as for a proxy, is refused too | Getting around the rules |
| A stranger is refused before the body of the request is read | Filling the memory |
| Wrong secrets, and requests from web pages, are logged at most once a minute, with their number. Nobody is locked out: all programs of a machine share `127.0.0.1`, so any of them, or a web page, could lock out the user. The secret has 256 random bits, written as 64 hexadecimal digits, and cannot be guessed | Filling the log |

**On the same machine,** the service runs as a unit of the user, and writes the file of the common interface, `$XDG_RUNTIME_DIR/tool-servers/debug-sandbox-service.json`. A unit of the system would not do there: a client such as yoke refuses a file and a port that belong to another user.

**On a machine of its own,** it is a unit of the system with an account of its own. It writes the same content to `/run/debug-sandbox-service/service.json`, the only folder in `/run` that the unit sees, mode 0640, with the group `sandbox-client`. A process can give a file only to a group that it is in [T], so the unit has `SupplementaryGroups=sandbox-client`. Besides the service, only the account of that name has that group.

**There, the service has no network of its own** (`PrivateNetwork=yes`). The firewall sees only packets, and an empty `/run` closes only sockets with a file. But some sockets of the system have none, and three could be reached from the account of the service [T]. So systemd opens port 7391, by a unit for the socket, and passes it to the service as its standard input. That works without `unsafe`. It takes only one on `127.0.0.1`. As a unit of a user, the service opens the port itself. [The units](units.md) are described in a document of their own.

**From another machine,** see below. The client then has the same file in the same place as for a local service, so it need not know where the service is.

**The secret gives all that the service can do.** It does not separate its clients from each other, except that the names of contexts cannot be guessed. It is not made for the open internet.

### From another machine: SSH with certificates

Decided by the owner: from the beginning, and in place of TLS in the service.

**An SSH certificate** is a public key with a name, an end date and limits, signed by an authority. Here, the authority is a key of the owner's own. A server trusts the authority, and not a list of single keys. So a new client needs no change on the server, a lost one is revoked or runs out, and the client does not have to accept an unknown machine at the first connection.

| | Made by | Lies |
|---|---|---|
| Two keys as authorities: for clients, and for machines | The owner, once | On neither the service's machine nor, if possible, in daily use: with a passphrase, or on a hardware key |
| The client's key | The client. It never leaves it | On the client, in `ssh-agent` or with a passphrase |
| The client's certificate | The authority for clients, for 52 weeks, and with no permission but forwarding | On the client. It is not secret |
| The machine's certificate | The authority for machines | On the service's machine |

```
ssh-keygen -s user_ca -I laptop -n sandbox-client -V +52w -O clear -O permit-port-forwarding client.pub
ssh-keygen -s host_ca -h -I sandbox-host -n sandbox-host ssh_host_ed25519_key.pub
```

The name behind the last `-n` is the one by which the client knows the machine. [The guide](ssh.md) has all steps.

**An account only for this,** `sandbox-client`, with `/bin/sh`, without a password, and with no folder that it can write to. It needs the shell, as the SSH server runs `ForceCommand` by it: with `nologin`, that is refused [T]. `ForceCommand` keeps it from any other command. A certificate cannot say which port may be reached, so the SSH server does:

```
HostCertificate /etc/ssh/ssh_host_ed25519_key-cert.pub
TrustedUserCAKeys /etc/ssh/sandbox_user_ca.pub
RevokedKeys /etc/ssh/sandbox_revoked
Match User sandbox-client
    AuthenticationMethods publickey
    AuthorizedKeysFile none
    AuthorizedPrincipalsFile /etc/ssh/sandbox_principals
    AllowTcpForwarding local
    PermitOpen 127.0.0.1:7391
    AllowStreamLocalForwarding no
    AllowAgentForwarding no
    X11Forwarding no
    PermitTunnel no
    PermitTTY no
    ClientAliveInterval 15
    ClientAliveCountMax 3
    ForceCommand /usr/local/bin/debug-sandbox-service access
```

With OpenSSH 10.2, a connection with such a certificate and configuration worked. `tests/logins.rs` takes these lines from here, and tries who is let in and what they can do. In CI they are a file in `/etc/ssh/sshd_config.d` [T]. `TrustedUserCAKeys` counts for the whole server, so the file of principals keeps these certificates to this account. The file of `RevokedKeys` must exist, or nobody can log in with a key, and `sshd -t` does not notice that it is missing [T].

**The two lines with `ClientAlive` are needed.** Without them, the SSH server did not notice a client that was silent, and its `access` went on [T, for 20 seconds]. With them, the server ends such a connection, here after about a minute.

**The connection.** `debug-sandbox-service connect NAME`, on the client, does this, and [a unit of the user](units.md#from-another-computer) can start it:

1. It looks whether its port is free here. Then it starts one `ssh`, with `-L 127.0.0.1:7391:127.0.0.1:7391`. In the same connection runs the only command that the account can run, `access`.
2. `access` prints the content of the service's file, prints it again each time it changes, and says when the service is gone: [below](#the-lines-of-access). `connect` writes that to `$XDG_RUNTIME_DIR/tool-servers/debug-sandbox-service.json` on the client, mode 0600, with NAME as `machine`, or deletes it. *Why so:* the connection stays up when the service is started anew, and the old secret would then be refused by the new service [T].
3. If the connection breaks, it deletes the file and begins again, after 1, 2, 4 and so on up to 60 seconds. It begins with 1 again only after a connection that held for 60 seconds. OpenSSH shuts out an address for some seconds after a few failed logins, and longer if it goes on trying [T].
4. It reads the end date of the certificate at each try, and every hour. It warns 30 days before, and says when it is over. To the SSH server's answer, that looks like any other refusal. A certificate that is over ends no connection that is there.

It uses the `ssh` of the system, and holds no keys.

**What of the user's configuration of `ssh` counts.** `connect` changes nothing in it. It reads `~/.ssh/config` and the file of the system, or only FILE with `--config FILE`.

| | |
|---|---|
| **Counts** | Where the machine is: `HostName`, `Port`. Which key: `IdentityFile`, `CertificateFile`, `IdentityAgent`. Which authority: `UserKnownHostsFile`, `GlobalKnownHostsFile`, `HostKeyAlias`. And what is not named here, such as the kinds of encryption |
| **Does not count,** as `connect` sets it | The account, which is `sandbox-client`, or that of `--account`. All that asks a question, goes into the background, shares a connection, starts a program or changes a file. Ways over other machines (`ProxyJump`) |
| **Is refused** | Further ports: `LocalForward`, `RemoteForward`, `DynamicForward`. `ssh` adds them all up, so `connect` says that they have to go |

- **The machine has to show a certificate,** for the name that `ssh` knows it by: `HostKeyAlias`, or else `HostName`, or else NAME. A key that the user has accepted before is not enough [T].
- **Only the named keys are tried** (`IdentitiesOnly`). `ssh` takes the certificate from `CertificateFile`, or from the file beside the key that ends in `-cert.pub`.
- **Nobody is asked.** A key with a passphrase has to be in `ssh-agent`, or the login is refused [T]. If there is no first line within 30 seconds, `connect` ends `ssh`, whatever that waits for.

**The file is there only while this connection works.** `connect` replaces it in one step. **It never replaces or deletes one that another program wrote,** such as a service on this computer. It says so, and puts its own there when the other one is gone. To tell them apart also after a kill, its own file has a second name in the same folder, as a hard link. Only one `connect` runs at a time, by a lock.

**No `ssh` is left.** `SIGTERM`, `Ctrl+C` and a closed terminal end it, after the file is deleted. If `connect` is killed, Linux kills `ssh`. The file then stays, with a port at which nobody listens, until the next `connect` starts [T].

**The port is the same on both sides,** as `Host` has it. So a client reaches one such service at a time, and one on its own machine is in the way. `connect --port NUMBER` is for a service with another port. `PermitOpen` has to name it too.

**The secret stays,** although SSH has checked the client: the end of the connection on the client is a port on `127.0.0.1`, which every program and web page there can try.

### The lines of `access`

This is the form between `access` and `connect`. Each line is one JSON object, of at most 10,000 bytes with its end:

```
{"service":{"address":"http://127.0.0.1:7391","interface":1,"name":"debug-sandbox-service","secret":"…"}}
{"service":null}
{"problem":"the file of the service cannot be read: Permission denied (os error 13)","service":null}
```

| Line | Meaning | `connect` then |
|---|---|---|
| `service` is an object | The service is there. This is all that is in its file | adds `machine`, and writes the file |
| `service` is `null` | There is no service | deletes the file, and waits for the next line |
| Also with `problem` | The file is there, and cannot be used. The text is for the user, and has nothing of the file in it | does the same, and shows the text |

- **The first line comes at once,** also if there is no service. So `connect` knows by it that the login has worked.
- **A line says what is so now,** and not what happened. `access` looks at the file twice a second. If the service was away for less, there is only the line with the new secret. A line is never older than the one before it.
- **`connect` passes over fields that it does not know,** so that later versions can add some. Anything that is no such line is a mistake, and the connection is ended.
- **`connect` does not trust the content.** A program that got out of the sandbox could write the file. So it checks that `address` is the port that it has passed on, and that `interface`, `name` and `secret` are as this service writes them. Only these get into the file. More than 200 lines in a minute end the connection too. What it shows of a text from there, or of `ssh`, has only visible ASCII characters, and at most 300 in a line. It never shows what was wrong in a line, as the secret could be in it.
- **There is no sign of life.** `connect` learns from `ssh` that the connection is gone, by `ServerAliveInterval`.

**The client is not trusted either.** `access` does not read its input, its environment or `SSH_ORIGINAL_COMMAND`. Another file can be given by `access --file FILE`, but only in the configuration of the SSH server. If a client reads slowly, `access` keeps the line that it has begun and the newest one, and leaves out what came between.

**How it ends.** Nobody tells `access` that the connection is gone, as it has no terminal. It waits for two things at once: for the time of the next look, and for the end of its output, which Linux reports also while nothing is written. With OpenSSH 10.2 of Ubuntu 26.04, its output is a pipe. No `access` was left [T] after:

- the client was killed
- the process of the SSH server for this connection was killed
- the client fell silent, as if the cable were pulled, with `ClientAliveInterval`
- one of two channels in the same connection ended, with more input sent than a pipe holds

### What the network changes

- **Broken connections are normal.** Contexts and `request_id` are for this: nothing is lost, and nothing happens twice. The service goes on without a connection until the times of section 8 are over.
- **Time.** An action took 0.2 to 7 ms on one machine [T]. The way there and back in a local network adds about a millisecond or less by cable, and some by radio [A]. SSH is set up once, and not for each request.
- **Programs are built and run with what the service's machine has:** its processor, its tools and its libraries.

## 10. What clients must do

- **Ask the user** before programs are run for the first time, if a model decides what is run. The tools with `runs` are meant. Whether a user can turn that question off is the client's matter
- Send only sources that the model or the user may see. A result has whatever the build puts into its messages
- Treat all output as untrusted: control characters, and text that is meant to mislead a model
- Make a context first, and delete it at the end
- Send a new `request_id` with each call, and the same one only to repeat it
- Stop a call by `stop`, and not by closing the connection

## 11. How it is built

- **Rust, one program**, without a part in C. Not built yet: GDB is driven by its machine interface (`--interpreter=mi3` [T]).
- **External programs** are looked for in `/usr/bin` only: `bwrap`, which is required, and `python3`. Later also `as`, `ld`, `objdump`, `readelf`, `cc`, `gdb`, `strace` and `nasm`. Links such as that of `cc` lead to `/etc/alternatives`.
- **Started by the user**, or by `systemd`, on a machine of its own with an account of its own. Clients do not start it. It has to work without a desktop and without anybody logged in, so there the way is a unit of the system with `User=`, `Delegate=yes`, `DelegateSubgroup=`, `RuntimeDirectory=`, `CacheDirectory=` and `SupplementaryGroups=`. On the user's own machine, it is a unit of the user. Both are part of the repository.
- **Not built yet: a debugger behind a border of its own** in the code, so that LLDB could come later. Only the names of some tools have GDB in them.
- **The sandbox behind another border,** so that a small virtual machine could take the place of `bwrap`.
- **The tools are described once,** in the code, and `info` is made from that. No test compares it with [the document](python.md) yet.
- **The log** is the standard error, which goes to the journal. Each call has one line: the name of the tool, `ok` or the code of the error, and the seconds. A name that the service does not know is written as `?`. If the service makes a mistake (a panic), only its place in the code is logged, as its text could have a part of a source in it.

## 12. The MCP adapter

**Not built yet.**

**HTTP is the base, and MCP a thin layer on it.** Editors, scripts, tests and programs in any language can use HTTP. MCP is how existing agents find tools without anybody writing a client for them. With both, one sandbox serves all.

```
 yoke, scripts, tests ───────── HTTP ─────────► the service ──► sandbox
 agents that speak MCP ── stdio ──► adapter ── HTTP ──┘
```

- **A command of the same program,** such as `debug-sandbox-service mcp`. The agent starts it, and it speaks MCP over standard input and output. It finds the service, also on another machine, and its secret like any other client: by the file of [section 9](#9-where-it-runs-and-who-may-use-it). It opens no port.
- **It keeps what a model should not have to handle:** one context for each connection, made at the first call and deleted at the end; `request_id`; and stopping.
- **The tools are the same** as by HTTP, with the same names, descriptions and schemas, as the common interface describes them in the form of MCP. Lists of tools cost tokens in every turn: one existing server measured about 17,300 tokens for its 98 tools, and 4,550 for a selection of 29.
- **Asking the user** is the task of the agent, which knows its user. The adapter marks the tools with `runs`, as the protocol allows.
- **Files** come as text in the calls: `source_code`. The adapter does not read the project by itself.

*Why yoke does not use the adapter:* it is no MCP client, sends unsaved text, and shows calls and stops in its own way. HTTP is the shorter way.

## 13. Tests

Without a network, in CI, with the external programs installed there. **CI has to be able to use `bwrap`:** Ubuntu 26.04 has the AppArmor profile for it, and GitHub offers that system [V]. So CI runs on `ubuntu-26.04`, by number, and not on `latest`. A test that needs a missing one fails in CI, and says elsewhere that it was skipped.

**`tests/run.sh` runs the tests in a unit of their own,** with a control group handed to them, as the service will have. With `cargo test` alone there is none, so the tests with a sandbox say that they were skipped. The unit has limits too, against a test that goes wrong.

**Tests that take all they can get** of memory, processes, processors or room could bring a machine down if a limit does not hold. They run only with `FLOODS=1`, which CI sets. Elsewhere they say that they were skipped, and `tests/run.sh` says it too. Set it only on a machine with nothing else on it.

**What is there is listed by requirement** in [a document of its own](checks.md). This is what the tests are to try:

- **The sandbox**, with small hostile programs: home, `/etc`, environment, other contexts, other processes, network, the service's own port and secret, further namespaces
- **Building,** as far as the sandbox does it: `.incbin` and `#include` of files outside; names with `..` or `/`; `gcc -wrapper`; an output that is a link, a pipe, a device or a folder; many files that together are too large. Not built yet: two includes of the same name; two builds at once
- **Starting:** `cc`; a program that is not there, not executable or of a wrong format; `exit(139)` and signal 11 are told apart; a thread of the service that ends; a forged report, and a starter that is killed
- **Limits:** no end, all processors in use, ignored signals, memory, processes without end, output without end, large files; a limit for all together; a context that makes room for another
- **Sessions** (not built yet): each tool in each state; a crash; a loop with a condition; a change of memory; output that looks like GDB's answers; a program that ends GDB, writes to its channel, or blocks all signals; two threads, of which both stand still and can be read; children after `fork`; `detach`, `kill` and `run` as raw commands; a command that takes too long; `int 0x80`; arguments with spaces, quotes and `$`
- **Python:** each kind of mistake and of result; files that would leave a trace if checking ran them, or that have the names of modules which the check needs; paths that lead out of the program or are not possible, after which the old files are still there; imports from `src` and from elsewhere; a test that never ends, or that ends Python; results that a test falsifies
- **Looking without running** (not built yet): calls of functions, by name and by pointer; `$_shell`; changes of memory and registers; quotes, brackets and line ends; the check of the service refuses all of them. The settings of GDB are tested by themselves, and refuse all but `$_shell`. The program is at the same place, with the same registers and memory, before and after
- **Addresses** (not built yet): one from `disassemble_with_objdump` works as a breakpoint, with and without the C library
- **The common interface:** `tests/interface.rs` has the rules that every tool server has. It needs only an address and a secret: with `TOOL_SERVER=FILE`, it tries a server that runs, by its file for clients. Further: each tool twice with the same `request_id`; a connection that breaks before, during and after a call; the service started anew between a call and its repeat; `stop` before, during and after its call; a second call at the same time; an unknown context
- **Ending:** the client dies, the service is killed, `SIGTERM`, times run out. No process and no file is left
- **Access:** no secret, a wrong one, `Origin`, `Host`; no address but `127.0.0.1` can be set; many wrong secrets, after which the right one still works
- **SSH,** with a server of the test's own: a password, a key without a certificate, one that has run out, one that is revoked, one for another account, another authority, a machine without a certificate; a shell, a terminal, another port, a port in the other direction. All are refused. The service starts anew while the connection stays up, and the client gets the new secret
  `tests/logins.rs` has the logins, with the configuration of this document, `tests/access.rs` and `tests/connect.rs` the two ends. `systemd/test.sh` goes the whole way, with two networks on one computer, and pulls the cable between them
- **Two machines,** by hand: Python programs over the network, and a connection that breaks in the middle ([tried](ssh.md#5-connect)). Not built yet: the real task below
- **The adapter** (not built yet): each tool against the service; the agent goes away; the service does not run
- **A real task** (not built yet), first as a test of the library, then by HTTP alone: find an index that is one too large in a sorting routine, by breakpoint, steps, registers and memory

## 14. Order of work

Each step is one pull request or a few. **The Python tools came before assembler and C.** They need nothing of steps 4, 6 and 7, so these come after the first release.

| | What | Done when | State |
|---|---|---|---|
| 1 | Sandbox and starter: runs a program, says how it ended, gives back one output | The hostile programs of section 13 find nothing, and CI runs them | Built |
| 2 | Control groups and limits; the unit of the system | Each limit holds and is named, also with nobody logged in | Built |
| 3 | The list of refused system calls | The external programs work, and the refused calls are refused | Built |
| 4 | GDB: input and output, start, step, continue, stop, freeze | The real task passes as a test of the library; so do threads, blocked signals, `fork`, and a false stop | Not built yet |
| 5 | HTTP: access, `info`, contexts, repeating, stopping | The tests of the common interface pass | Built |
| Python | [The 6 tools for Python](python.md) | A program of several files is checked, run, tested and repaired | Built, but for a debugger |
| 6 | The 8 tools for building, looking at files and running | yoke builds and runs a small program, on the same machine | Not built yet |
| 7 | The 7 tools for debugging | yoke does the real task | Not built yet |
| 8 | `connect`, `access`, and the guide for the machine | The tests of SSH pass, and the real task works over the network | Built. Python programs in place of the real task |
| 9 | Documentation, first release | Somebody else can set it up with the guide alone | Released as 0.1.0, as a package with all that [the guide](setup.md) needs. Nobody else has set it up with the guide alone yet ([row 8](checks.md#open-checks)) |
| Later | The MCP adapter | An agent that speaks MCP does the real task with it | Not built yet |

The parts with the most risk come first. If one of them fails, little is lost.

## 15. What exists already

Looked up on 30 December 2026, in the projects' own descriptions. None of them was installed or tried.

**Debuggers for models: there are many. One was found that starts GDB in containers, and none that builds, limits and debugs.** All of these speak MCP.

| Project | Stars, licence | What it has | What is missing here |
|---|---|---|---|
| [BeaCox/gdb-mcp](https://github.com/BeaCox/gdb-mcp) | 15, MIT, Python | The nearest: several GDB sessions, 98 tools, also over HTTP, cleaning up, careful documentation | Building, a sandbox, limits. Its [security policy](https://github.com/BeaCox/gdb-mcp/blob/main/SECURITY.md) says to use containers or virtual machines for programs that are not trusted |
| [debugmcp/mcp-debugger](https://github.com/debugmcp/mcp-debugger) | 201, MIT, TypeScript | Eight languages, C and C++ by CodeLLDB | A sandbox. It is made for source code; nothing is said about assembler |
| [signal-slot/mcp-gdb](https://github.com/signal-slot/mcp-gdb) | 164, none found, JavaScript | GDB with stepping, memory, registers | Building, a sandbox. Without a licence, it cannot be built upon |
| [pansila/mcp_server_gdb](https://github.com/pansila/mcp_server_gdb) | 69, MIT, Rust | Several sessions, registers, memory | Building, a sandbox. No change since September 2025 |
| [smadi0x86/MDB-MCP](https://github.com/smadi0x86/MDB-MCP) | 75, GPL-3.0, Python | GDB and LLDB | A sandbox: its own text advises to use one |
| [Mistyovo/gdb-mcp](https://github.com/Mistyovo/gdb-mcp) | not looked up, MIT | GDB in Docker containers that are thrown away | Building, an HTTP interface and limits, by its description |

**Sandboxes for programs: there are good ones, and none has a debugger.** For step 1, [sandkasten](https://github.com/Defelo/sandkasten) (Rust) and go-judge are worth reading.

| Project | Stars, licence | | What is missing here |
|---|---|---|---|
| [OpenSandbox](https://github.com/alibaba/OpenSandbox) | 18,700, Apache-2.0 | HTTP interface, MCP, files, commands | Needs Docker and Python. No debugger |
| [microsandbox](https://github.com/microsandbox/microsandbox) | 9,700, Apache-2.0, Rust | Small virtual machines, so a harder border than `bwrap` | Needs KVM. No debugger |
| [Judge0](https://github.com/judge0/judge0), [Piston](https://github.com/engineer-man/piston) | 4,500, GPL-3.0; 2,900, MIT | Run a program and give back its output | No sessions |

### Which is better

| | For | Against |
|---|---|---|
| **A. Build it, as in this document** | One border around GDB and the program; the same limits for building and debugging; HTTP that fits; one program to install | The most work, above all sandbox and sessions |
| B. Put BeaCox/gdb-mcp into a sandbox | Quick to have; many functions for GDB | The sandbox, limits, building and contexts still have to be written, and they are the difficult part. The service would depend on a young project of two people, on Python, and on MCP as its base |
| C. OpenSandbox or microsandbox, with GDB inside | The border is maintained by others | Sessions and stops still have to be written. Docker or KVM becomes a condition for a small tool |

**Recommendation: A.** What exists has solved the simpler half, which is to pass commands to GDB. Nothing found joins it to a sandbox, building and limits, and that is what the service is for. Two things are worth taking from the others:

- **Before step 4,** read how BeaCox/gdb-mcp handles GDB's machine interface, sessions and ending, and try it for an hour with the real task. MIT allows use of its code, with its notice
- **The sandbox is behind a border in the code** ([section 11](#11-how-it-is-built)), so that microsandbox or another virtual machine can take the place of `bwrap`

If one of the steps 1 to 4 of the order of work fails, B is the way back.

## 16. Decisions and open questions

**Decided by the owner on 30 December 2026:** a service and repository of its own; its name, `debug-sandbox-service`; models may run programs in it; the MIT licence, as for yoke; HTTP stays as the general interface, and MCP may come on top of it; the service will in practice run on another machine in the network, so that it can be isolated further; clients on another machine come by SSH with certificates, from the first version on.

**Decided by the owner on 31 December 2026,** after the second review:

| Question | Decision |
|---|---|
| A second interface, with workspaces, jobs and sessions as resources? | **No,** only the common one, in the first release. It is much less to build and test, any program can use it, and all of the fine tools are there |
| Whole folders of includes? | **Not at first.** Includes are named one by one |
| Does yoke's yolo mode run programs without a question? | **Yes.** That is what it is for |
| Which system for the machine? | **Ubuntu 26.04** |

**Decided by the owner on 1 January 2027:** the service is built as in this document, and in Rust.

Open. The text above assumes the recommendations, and the work goes on with them.

| | Question | Recommendation |
|---|---|---|
| 1 | May sessions change registers and memory? | **Yes.** It is a normal part of finding a mistake, and changes nothing outside the sandbox |
| 2 | Raw commands of GDB? | **Yes.** Otherwise each missing feature needs a new version |
| 3 | Contexts that outlive the service? | **No.** The client has the sources |
| 4 | MCP in the first release, or after it? | **After it.** The interface has to settle first |
