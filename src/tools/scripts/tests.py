# Runs pytest, and tells the service of each test as it ends. So the results are
# there too if a later test never ends, or ends Python. What the tests do can
# change all of this, so the service does not trust it.
import sys

# What pytest and this need comes from the system, and not from the program.
sys.path.pop(0)

import json
import os
import re

# The standard input leads to the service. No other program gets it.
REPORT = open(os.dup(0), "wb")
nothing = os.open(os.devnull, os.O_RDONLY)
os.dup2(nothing, 0)
os.close(nothing)

MOST = 20  # Failures that are sent.
WORK = "/work"
SRC = sys.argv.pop(1)  # The second place for imports, or nothing.


def send(**fields):
    REPORT.write(json.dumps(fields, ensure_ascii=False).encode("utf-8", "replace") + b"\n")
    REPORT.flush()


try:
    import pytest
except ModuleNotFoundError:
    send(missing=True)
    sys.exit()
send(missing=False)
sys.path[:0] = [WORK, SRC] if SRC else [WORK]


def cut(text, most):
    """Leaves out the middle: what was called is at the beginning, and why it failed at the end."""
    if len(text) <= most:
        return text
    return f"{text[:most // 3]}\n[…]\n{text[-(most - most // 3 - 5):]}"


def own(path):
    """The path in the program, if it is one of its files."""
    if path.startswith("<"):  # Such as <frozen importlib._bootstrap>.
        return None
    path = os.path.normpath(os.path.join(os.getcwd(), path))
    return path.removeprefix(f"{WORK}/") if path.startswith(f"{WORK}/") else None


# A line of the program in a traceback, or in an error of syntax.
LINE = re.compile(r'^(?:([^\s:][^:\n]*):(\d+): |E\s+File "([^"\n]+)", line (\d+))', re.MULTILINE)


def read(report):
    """Where the program was last, why it failed, and how it came there."""
    text = report.longreprtext
    lines = [(own(found[1] or found[3]), found) for found in LINE.finditer(text)]
    lines = [(path, found) for path, found in lines if path]
    if lines:
        path, found = lines[-1]
        place = f"{path}:{found[2] or found[4]}"
        # What is before that is pytest itself.
        text = text[lines[0][1].start():]
    else:
        place, line, _ = report.location
        if line is not None:
            place = f"{place}:{line + 1}"
    crash = getattr(report.longrepr, "reprcrash", None)
    whole = [line for line in text.splitlines() if line.strip()]
    errors = [line[1:].strip() for line in whole if line.startswith("E ")]
    message = crash.message.strip().partition("\n")[0] if crash else (errors or whole or [""])[-1]
    return place, message, text


class Reporter:
    def __init__(self):
        self.failures = 0

    def pytest_configure(self, config):
        self.config = config

    def pytest_collectstart(self, collector):
        if collector.nodeid:
            send(at=cut(collector.nodeid, 300))

    def pytest_collectreport(self, report):
        if report.failed:
            self.failed(report, "errors")
        elif report.skipped:
            send(count="skipped")

    def pytest_collection_finish(self):
        send(at=None)

    def pytest_runtest_logstart(self, nodeid):
        send(at=cut(nodeid, 300))

    def pytest_runtest_logreport(self, report):
        kind = self.config.hook.pytest_report_teststatus(report=report, config=self.config)[0]
        if kind in ("passed", "xpassed"):
            send(count="passed")
        elif kind in ("skipped", "xfailed"):
            send(count="skipped")
        elif kind == "failed":
            self.failed(report, "failed")
        elif kind == "error":
            self.failed(report, "errors")

    def pytest_runtest_logfinish(self):
        send(at=None)

    def failed(self, report, kind):
        self.failures += 1
        if self.failures > MOST:
            return send(count=kind)
        place, message, text = read(report)
        details = cut(text, 1400)
        for name, output in report.sections:
            details += f"\n--- {name}\n{cut(output, 500)}"
        send(
            count=kind,
            test=cut(report.nodeid, 300),
            place=cut(place, 300),
            message=cut(message, 500),
            details=cut(details, 2000),
        )

    @pytest.hookimpl(tryfirst=True)
    def pytest_sessionfinish(self, session):
        # Each failure was sent. So they are not among the output once more.
        session.config.option.tbstyle = "no"


sys.argv[0] = "pytest"
code = pytest.main(plugins=[Reporter()])
send(end=True)
sys.exit(code)
