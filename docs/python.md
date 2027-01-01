# The Python tools

The box `python`: "Run Python programs in a sandbox". [The rules for all tools](tools.md#2-rules-for-all) hold here too, and [the specification](spec.md) says what stands behind them. All examples are made up to show the form.

**Being built.** Checking a program and running its tests come next, and later a live debugger.

| Tool | Files | `runs` | Longest, in seconds |
|---|---|---|---|
| [`put_python_files`](#put_python_files) | `files` | | 20 |
| [`write_python_file`](#write_python_file) | | | 20 |
| [`run_python`](#run_python) | | Yes | 130 |
| [`list_python_packages`](#list_python_packages) | | | 20 |

## The program folder

A Python program is a tree of files, and not one file. So each context has a **program folder**, empty at first. The model puts files there, and programs see it. It ends with the context.

**The common interface sends only the last part of a file's path,** so that a server does not learn how a workspace looks. But `shop/cart.py` has to be in a folder `shop`, or `import shop.cart` fails. So the model says the folder, and one call is for one folder.

**The program folder can be older than the workspace.** After a file was edited, it has to be put again. Nobody but the model can know that, so the descriptions say it.

| | |
|---|---|
| Paths in the program | With `/`, such as `shop/cart.py`. At most 10 parts, each 1 to 100 letters a to z, digits, `.`, `_` and `-`, beginning with a letter, a digit or `_`. So there is no `..`, no hidden file, and nothing that looks like an option |
| Room | At most 500 files, 16 MB each, 64 MB together. A request has at most 24 MB, which is about 17 MB of files |
| A call that is not possible | Changes nothing. None of its files is written, and none is deleted |
| What a program writes there | Is gone when it ends, so each run begins anew. The result names the files |
| A path | Is a file or a folder. With a file `shop`, there can be no `shop/cart.py` |

## Files

### `put_python_files`

Puts files of the workspace into a folder of the program. An existing file is replaced.

| Argument | Type | Required | |
|---|---|---|---|
| `files` | list of text | yes | Paths in the workspace, 1 to 32. All go into the same folder, by their last part. They need not be text |
| `folder` | text | no | The program folder itself |
| `start_empty` | true or false | no | False. True deletes all files of the program first, as after renaming a module |

**Result:** `put`, the new paths; `all_files`, what the program folder now has, at most 100; `file_count`, how many there are. Two files of the same name in one call are `invalid_request`.

```json
{"folder": "shop", "files": ["src/shop/__init__.py", "src/shop/cart.py"]}
```
```json
{"put": ["shop/__init__.py", "shop/cart.py"], "all_files": ["main.py", "shop/__init__.py", "shop/cart.py"], "file_count": 3}
```

### `write_python_file`

Writes a file that is not in the workspace, such as a small trial or its input.

| Argument | Type | Required | |
|---|---|---|---|
| `path` | text | yes | Such as `try.py` |
| `source_code` | text | yes | At most 64,000 characters. It can be empty, but yoke takes an empty text for a missing one. So the description asks for a comment in an empty file |

**Result:** as for `put_python_files`.

## Running

### `run_python`

Runs a program until it ends.

| Argument | Type | Required | |
|---|---|---|---|
| `script_path`, `module` | text | one of them | A module is run as by `python -m`, such as `shop.main` |
| `arguments` | list of text | no | Given to the program exactly as they are |
| `environment_vars` | names and values | no | |
| `stdin` | text | no | Empty. At most 16,000 characters |
| `timeout_seconds` | whole number | no | 30, from 1 to 120 |

**Result:** `ended`, `exit_code`, `signal`, `stdout`, `stderr`, `duration_ms`, as for [`execute_binary`](tools.md#execute_binary); `stopped_at`, after a timeout; `files_left`, the first 20 files that are new or changed, each with `path` and `size`; `files_put`, how many calls ago files were last put or written.

An exception that nobody caught is in `stderr`, as Python writes it, with `exit_code` 1.

```json
{"script_path": "main.py", "timeout_seconds": 5}
```
```json
{"ended": "timeout", "exit_code": null, "signal": null, "stdout": "reading orders\n", "stderr": "", "duration_ms": 5210,
 "stopped_at": ["MainThread: shop/cart.py:31 in next_page", "MainThread: main.py:12 in <module>"],
 "files_left": [], "files_put": "1 call ago"}
```

- **How it is started:** `python3 -B -X faulthandler`, in `/work`. With `PYTHONUNBUFFERED=1`, all that was printed has arrived when the program is ended. `PYTHON_CPU_COUNT=2` makes `os.cpu_count()` fit the limit. `PYTHON_DISABLE_REMOTE_DEBUG=1` turns off attaching from outside. A call can set others
- **`stopped_at`:** when the time is over, the program gets `SIGABRT`, and Python writes the stack of each thread. The service takes this text out of `stderr`, at most 50 lines. After 1 s, all is ended. A program that handles or ignores the signal has an empty list. A program can write such a text itself, so it is as little trusted as the rest
- **`files_left`** comes from the starter, as the service opens nothing that was made in a sandbox. Names can be anything that the program wanted

**What the sandbox refuses, as Python shows it** [T]:

| | |
|---|---|
| A file over 16 MB, also shared memory | `OSError: [Errno 27] File too large`. Python ignores the signal for it, so the program goes on |
| More than 512 MB of memory, with all that was written to `/work`, `/tmp` and `/dev/shm` | The program is ended, without a `MemoryError`: `limit` is `memory` |
| The internet, and names of other machines | `OSError`, `socket.gaierror` |
| A list of network devices (`socket.if_nameindex`) | `OSError` |
| Changing the limit for core files (`resource.setrlimit`) | `ValueError` |
| More than 64 processes and threads | `RuntimeError` or `BlockingIOError`, and the program goes on |

`notes` explains a missing package, a module that a script cannot find although it is in the program, and a file that is too large.

### `list_python_packages`

No arguments. **Result:** `python`, such as `"3.14.4"`; `packages`, names as they are installed, with versions. At most 300.

```json
{"python": "3.14.4", "packages": {"pyflakes": "3.4.0", "pytest": "9.0.2"}}
```

It reads the lists of installed packages, and imports none, and nothing of the program. It runs in a sandbox all the same. The names to import can differ, and the description says so.

**The packages are those of the machine,** from Ubuntu. None can be installed by a call: there is no network, and installing runs strangers' code.

## Errors

Besides [those of all tools](tools.md#errors):

| `code` | When |
|---|---|
| `invalid_request`, 400 | A path that is not possible, two files of the same name, or a path that would be a file and a folder |
| `no_such_file`, 422 | `script_path` is not in the program. The message names what is |
| `missing`, 424 | Python is not on the machine of the service, or the sandbox does not work |
| `too_large`, 413 | No room in the program folder, or a file that is too large |
