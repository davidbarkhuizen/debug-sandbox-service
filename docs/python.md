# The Python tools

The box `python`: "Check, run and test Python programs in a sandbox". [The rules for all tools](tools.md#2-rules-for-all) hold here too, and [the specification](spec.md) says what stands behind them. All examples are made up to show the form.

**All that is described here is built,** but for what is marked. **Not built yet:** a live debugger for Python. It has no description here either.

| Tool | Files | `runs` | Longest, in seconds |
|---|---|---|---|
| [`put_python_files`](#put_python_files) | `files` | | 20 |
| [`write_python_file`](#write_python_file) | | | 20 |
| [`check_python_code`](#check_python_code) | | | 40 |
| [`run_python`](#run_python) | | Yes | 130 |
| [`run_pytest`](#run_pytest) | | Yes | 130 |
| [`list_python_packages`](#list_python_packages) | | | 20 |

## Requirements

Beside [those of the service](spec.md#3-requirements). [What tests each of them](checks.md#the-python-tools) is in a document of its own.

| ID | Requirement | State |
|---|---|---|
| PY-1 | A model can check, run, test and debug a Python program of several files and folders, as the client has it when it sends it | Built, but for debugging |
| PY-2 | A client needs no code for the Python tools. All of it is in the service, behind the common interface | Built |
| PY-3 | Checking a program does not run it | Built |
| PY-4 | A tool that only looks at a stopped program calls none of the program's code. What it did not run is marked | Not built yet |
| PY-5 | A tool that can run the program's code has `runs`, and its description says so | Built |
| PY-6 | A large value is cut in the sandbox, before it is sent, and the result says how large it is | Not built yet: it is for the debugger |
| PY-7 | If a run ends by its limit of time, the result says where each thread was, if the program still can | Built |
| PY-8 | How a program ended, and which limit it reached, is found out from outside the program. It does not depend on the program or its debugger | Built, without a debugger |
| PY-9 | A result of tests has each test that was finished, also if a later one never ends or crashes Python | Built. Those that failed are named, and the others are only counted |
| PY-10 | The model can find out which Python and which packages there are. Nothing is installed by a call | Built |
| PY-11 | No program changes the files that the next run sees | Built |

## The program folder

A Python program is a tree of files, and not one file. So each context has a **program folder**, empty at first. The model puts files there, and programs see it. It ends with the context.

**Files keep their paths.** The client sends each file with its path in the workspace, and it lies at the same path in the program. So one call is enough for the files of all folders, and a traceback names a path that the model knows. The service checks each path itself, and does not rely on the client.

**Python looks for imports in two places,** in `run_python` and in `run_pytest`:

- **The top folder.** A script has its own folder in place of it, as always in Python
- **`src`,** if the program has files in it. So a project with `src/shop/cart.py` needs no argument either: `import shop.cart` finds it. With a file `src/__init__.py`, `src` is itself a package, imported as `src.shop`, and then it is no place for imports

For other folders, a call of `run_python` can set `PYTHONPATH`, such as `services/billing`. That counts in place of `src`. Programs that tests start by themselves do not know `src`.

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

Copies files of the workspace into the program. They keep their paths. An existing file is replaced.

| Argument | Type | Required | |
|---|---|---|---|
| `files` | list of text | yes | Paths in the workspace, 1 to 100. They need not be text |
| `start_empty` | true or false | no | False. True deletes all files of the program first, in all folders and also those of earlier calls, as after renaming a module. So only the first of several calls can have it |

**Result:** `put`, the paths; `all_files`, what the program folder now has, at most 100; `file_count`, how many there are. Two files with the same path in one call are `invalid_request`. The error for a path that is not possible says which file it is by its place in the list.

```json
{"files": ["src/shop/__init__.py", "src/shop/cart.py", "tests/test_cart.py"]}
```
```json
{"put": ["src/shop/__init__.py", "src/shop/cart.py", "tests/test_cart.py"], "all_files": ["main.py", "src/shop/__init__.py", "src/shop/cart.py", "tests/test_cart.py"], "file_count": 4}
```

**If `start_empty` deleted files,** `notes` says so, as models did not notice it by themselves: how many, up to 5 of their paths, and that a further call must not have it. A file that the same call put again does not count. Long paths are left out, so that the note has at most 300 characters. A client can cut what is longer.

### `write_python_file`

Writes a file that is not in the workspace, such as a small trial or its input.

| Argument | Type | Required | |
|---|---|---|---|
| `path` | text | yes | Such as `try.py` |
| `source_code` | text | yes | At most 64,000 characters. It can be empty, but yoke takes an empty text for a missing one. So the description asks for a comment in an empty file |

**Result:** as for `put_python_files`.

## Checking

### `check_python_code`

Looks for mistakes without running anything: first Python's own compiler, then [pyflakes](https://github.com/PyCQA/pyflakes), which finds wrong names.

| Argument | Type | Required | |
|---|---|---|---|
| `paths` | list of text | no | All `.py` files of the program |

**Result:** `ok`, true if there is no `error`; `problems`, at most 100, the errors first, each with `path`, `line`, `severity` and `message`. `error` is what Python cannot compile. `warning` is all else: an undefined name, an import that is not used, and what the compiler warns of. `line` is null if it is not known.

```json
{"paths": ["shop/cart.py"]}
```
```json
{"ok": true, "problems": [{"path": "shop/cart.py", "line": 9, "severity": "warning", "message": "undefined name 'totl'"}]}
```

- **Nothing of the program is run or imported.** Python compiles the files and throws the result away. It starts with `-I` and in another folder, so a file `json.py` of the program is not taken for the module that the check itself needs
- **A file with the name of a module of Python,** such as `random.py`, gets a warning, if it is in the top folder, or in `src` while that is a place for imports. It is a frequent mistake: `import random` then finds the wrong one
- **Source can be hostile to the compiler too,** so it is checked in a sandbox, with the same limits and 30 s. If Python does not survive a file, or if that takes too long, that is an `error` of this file. `notes` says how many files after it were not checked
- `ok` does not mean that the program is right, or that the modules that it imports are there. The description says so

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

- **How it is started:** `python3 -B -X faulthandler`, in `/work`. With `PYTHONUNBUFFERED=1`, all that was printed has arrived when the program is ended. `PYTHON_CPU_COUNT=2` makes `os.cpu_count()` fit the limit. `PYTHON_DISABLE_REMOTE_DEBUG=1` turns off attaching from outside. `PYTHONPATH=/work/src` is set if `src` is [a place for imports](#the-program-folder). A call can set others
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

`notes` explains a file that is too large, and a module that was not found:

- **It is in the program:** in which folder, where Python looks, and that `PYTHONPATH` adds a folder. These are two notes, so that none has more than 300 characters
- **Its first part was found, and the rest is elsewhere:** `shop.cart` is there, but Python found another `shop` first
- **It is not in the program:** both reasons are named. Its files were not put or lie in another folder, or it is a package that is not installed. The service cannot know which

### `run_pytest`

Runs tests with [pytest](https://docs.pytest.org).

| Argument | Type | Required | |
|---|---|---|---|
| `tests` | list of text | no | Files, folders, or names as pytest writes them: `tests/test_cart.py::test_total`. All |
| `keyword` | text | no | Only tests whose names fit, as by `-k`. At most 1,000 characters |
| `stop_at_first` | true or false | no | False |
| `timeout_seconds` | whole number | no | 60, from 1 to 120, for all together |

**Result:** the fields of `run_python`; `counts`: `passed`, `failed`, `errors`, `skipped`; `failures`, the first 20, each with `test`, `place`, `message` and `details`; `unfinished`, the test that was running when Python ended, or the file that was being imported. It is null if all came to their end.

```json
{"tests": ["tests"], "timeout_seconds": 10}
```
```json
{"ended": "timeout", "exit_code": null, "signal": null, "duration_ms": 10210, "stdout": "F.", "stderr": "",
 "counts": {"passed": 1, "failed": 1, "errors": 0, "skipped": 0},
 "failures": [{"test": "tests/test_cart.py::test_total", "place": "shop/cart.py:2", "message": "IndexError: list index out of range",
               "details": "tests/test_cart.py:7: in test_total\n    assert total([1, 2]) == 3\n…"}],
 "unfinished": "tests/test_pages.py::test_last_page", "stopped_at": ["MainThread: shop/pages.py:17 in pages", "MainThread: tests/test_pages.py:5 in test_last_page"],
 "files_left": [], "files_put": "1 call ago"}
```

- **A failed test is a result.** So is a file that cannot be imported, or a fixture that fails: these are `errors`. The other files still run
- **How it counts:** as pytest does. One that was expected to fail and did is `skipped`, and one that was expected to fail and did not is `passed`. One that passes and then fails at its end is both `passed` and one of the `errors`
- **`place`** is the last line of the program itself that ran, and not one of a library. `message` is the first line of the reason. `details` has at most 2,000 characters: the traceback from that first line of the program on, and what the test printed. Long ones lose their middle
- **Each test is told as it ends,** by a small plugin of the service. So what was finished is known, also if a later test never ends, or ends Python by `os._exit`. `notes` says it if Python ended before pytest did, as its `exit_code` can be 0 then
- **The results are only as honest as the program.** The tests run in the same process as pytest and the plugin, so a hostile one can write what it wants. Only `ended`, `exit_code`, `signal`, `limit` and `duration_ms` are known from outside. The description says so. The service reads at most 4 MB of what the plugin tells, in lines of at most 20,000 bytes
- **How it is started:** as `run_python`, in `/work`, and with `/work` as the first place for imports. `/work/src` comes right after it, if it is [one](#the-program-folder). pytest itself is loaded before that, so a `json.py` or `src/json.py` of the program does not break it. That is why `src` does not come by `PYTHONPATH` here. `pytest.ini`, `conftest.py` and `pyproject.toml` of the program count. An option there that needs a plugin which is not installed is an error of pytest, in `stderr`
- **`stdout`** has the short words of pytest, with its warnings. `stderr` says why it could not begin. `stopped_at` leaves out the lines of pytest
- Other options are left out on purpose. Who needs one, or a `PYTHONPATH`, runs `module: "pytest"` by `run_python`, and reads its text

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
| `invalid_request`, 400 | A path that is not possible, two files with the same path, more than 100 files, or a path that would be a file and a folder |
| `no_such_file`, 422 | `script_path`, or one of `paths` or `tests`, is not in the program. The message names what is |
| `missing`, 424 | Python, pyflakes or pytest is not on the machine of the service, or the sandbox does not work. The message says which |
| `too_large`, 413 | No room in the program folder, or a file that is too large |
