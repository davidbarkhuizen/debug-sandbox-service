# The Python tools

The box `python`: "Run Python programs in a sandbox". [The rules for all tools](tools.md#2-rules-for-all) hold here too, and [the specification](spec.md) says what stands behind them. All examples are made up to show the form.

**Being built.** There are the two tools for files. Running a program comes next, then checking it and running its tests.

| Tool | Files | `runs` | Longest, in seconds |
|---|---|---|---|
| [`put_python_files`](#put_python_files) | `files` | | 20 |
| [`write_python_file`](#write_python_file) | | | 20 |

## The program folder

A Python program is a tree of files, and not one file. So each context has a **program folder**, empty at first. The model puts files there, and programs see it. It ends with the context.

**The common interface sends only the last part of a file's path,** so that a server does not learn how a workspace looks. But `shop/cart.py` has to be in a folder `shop`, or `import shop.cart` fails. So the model says the folder, and one call is for one folder.

**The program folder can be older than the workspace.** After a file was edited, it has to be put again. Nobody but the model can know that, so the descriptions say it.

| | |
|---|---|
| Paths in the program | With `/`, such as `shop/cart.py`. At most 10 parts, each 1 to 100 letters a to z, digits, `.`, `_` and `-`, beginning with a letter, a digit or `_`. So there is no `..`, no hidden file, and nothing that looks like an option |
| Room | At most 500 files, 16 MB each, 64 MB together. A request has at most 24 MB, which is about 17 MB of files |
| A call that is not possible | Changes nothing. None of its files is written, and none is deleted |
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

## Errors

Besides [those of all tools](tools.md#errors):

| `code` | When |
|---|---|
| `invalid_request`, 400 | A path that is not possible, two files of the same name, or a path that would be a file and a folder |
| `too_large`, 413 | No room in the program folder, or a file that is too large |
