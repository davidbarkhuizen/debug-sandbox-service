# Looks for mistakes in files of /work, and runs nothing of them. Started with -I,
# so that nothing is imported from there either. Paths come as JSON. For each
# file, one line goes out as soon as it is known: how many problems there are,
# and the first of them. If Python does not survive a file, its line is missing.
# The argument is the second place for imports, or empty.
import ast
import json
import sys
import warnings

MOST = 100  # Of the warnings of all files together that are sent.
LONGEST = 300  # Characters of a message.
SRC = sys.argv[1].removeprefix("/work/")

try:
    from pyflakes import checker
except ModuleNotFoundError:
    print(json.dumps("no pyflakes"))
    sys.exit()
print(json.dumps("ready"), flush=True)


def check(path, source):
    """Gives lines, whether they are errors, and messages."""
    found = []
    with warnings.catch_warnings(record=True) as caught:
        warnings.simplefilter("always")
        try:
            tree = compile(source, path, "exec", ast.PyCF_ONLY_AST, dont_inherit=True)
            compile(tree, path, "exec", dont_inherit=True)
        except SyntaxError as error:
            kind = type(error).__name__
            kind = "" if kind == "SyntaxError" else f"{kind}: "
            return [(error.lineno or None, True, f"{kind}{error.msg}")]
        except (RecursionError, MemoryError):
            return [(None, True, "it is nested too deeply for Python")]
        except ValueError as error:
            return [(None, True, str(error))]
    found.extend((one.lineno, False, str(one.message)) for one in caught)
    try:
        messages = checker.Checker(tree, filename=path).messages
    except RecursionError:
        found.append((None, False, "it is nested too deeply to look for wrong names"))
    else:
        found.extend((one.lineno, False, one.message % one.message_args) for one in messages)
    return found


def hides(path):
    """The module of the standard library that has the same name."""
    if SRC:
        path = path.removeprefix(f"{SRC}/")
    first, _, rest = path.partition("/")
    if not rest:
        first = first.removesuffix(".py")
    is_module = rest == "__init__.py" or not rest
    return first if is_module and first in sys.stdlib_module_names else None


room = MOST
for path in json.load(sys.stdin):
    with open(f"/work/{path}", "rb") as file:
        found = check(path, file.read())
    if name := hides(path):
        message = f"{name} is also a module of Python. Only one of the two can be imported, so use another name"
        found.append((1, False, message))
    # Each once, and by lines.
    found = sorted(set(found), key=lambda one: (one[0] or 0, one[2]))
    # Errors are always sent. There is at most one in a file.
    errors = [one for one in found if one[1]]
    others = [one for one in found if not one[1]][:room]
    room -= len(others)
    sent = [(line, is_error, text[:LONGEST]) for line, is_error, text in errors + others]
    print(json.dumps([len(found), sent]), flush=True)
