//! `run_pytest`, as a client sees it.

mod common;
#[path = "common/dialog.rs"]
mod dialog;
#[path = "common/here.rs"]
mod here;
#[path = "common/http.rs"]
mod http;

use common::package;
use dialog::{Dialog, has_note, result, start, with};
use serde_json::{Value, json};

fn ready() -> Option<Dialog> {
    package("pytest").then(start).flatten()
}

impl Dialog {
    #[track_caller]
    fn test(&self, arguments: Value) -> Value {
        result(&self.call("run_pytest", arguments))
    }

    /// Writes one file of tests, and runs all.
    #[track_caller]
    fn run(&self, source: &str) -> Value {
        self.write("test_it.py", source);
        self.test(json!({ "timeout_seconds": 20 }))
    }
}

/// How many passed, failed, were errors, and were skipped.
fn counts(result: &Value) -> [u64; 4] {
    ["passed", "failed", "errors", "skipped"]
        .map(|kind| result["counts"][kind].as_u64().expect("a number"))
}

const CART: &str = "def total(all):\n    return sum(all[i] for i in range(len(all) + 1))\n";

#[test]
fn a_program_is_repaired_by_its_tests() {
    let Some(dialog) = ready() else { return };
    dialog.write("shop/cart.py", CART);
    dialog.write(
        "tests/test_cart.py",
        "from shop.cart import total\n\ndef test_none():\n    assert total([]) == 0\n\n\
         def test_total():\n    print('adding')\n    assert total([1, 2]) == 3\n",
    );
    let run = dialog.test(json!({ "tests": ["tests/test_cart.py::test_total"] }));
    assert_eq!(counts(&run), [0, 1, 0, 0], "{run}");
    assert_eq!(
        (&run["ended"], &run["exit_code"]),
        (&json!("exit"), &json!(1))
    );
    assert_eq!(run["unfinished"], Value::Null);
    let failure = &run["failures"][0];
    assert_eq!(failure["test"], "tests/test_cart.py::test_total");
    // Where it was raised, and not only the test.
    assert_eq!(failure["place"], "shop/cart.py:2");
    assert_eq!(failure["message"], "IndexError: list index out of range");
    let details = failure["details"].as_str().expect("text");
    assert!(
        details.starts_with("tests/test_cart.py:8: in test_total\n"),
        "{details}"
    );
    assert!(
        details.contains("\n--- Captured stdout call\nadding\n"),
        "{details}"
    );
    // It is said once, and nothing is left behind.
    assert!(!run["stdout"].to_string().contains("IndexError"), "{run}");
    assert_eq!(
        (&run["stderr"], &run["files_left"]),
        (&json!(""), &json!([]))
    );
    assert_eq!(run["files_put"], "1 call ago");
    assert!(has_note(&run, "no instruction"));

    dialog.write("shop/cart.py", "def total(all):\n    return sum(all)\n");
    let run = dialog.test(json!({}));
    assert_eq!(counts(&run), [2, 0, 0, 0], "{run}");
    assert_eq!(
        (&run["exit_code"], &run["failures"]),
        (&json!(0), &json!([]))
    );
}

#[test]
fn each_kind_of_result_is_counted() {
    let Some(dialog) = ready() else { return };
    dialog.write("test_import.py", "import requests_that_is_not_there\n");
    dialog.write("test_syntax.py", "x = 1\ndef f(:\n");
    dialog.write(
        "test_left_out.py",
        "import pytest\npytest.skip('not now', allow_module_level=True)\n",
    );
    let source = "\
import pytest, unittest
def test_good(): pass
def test_compares():
    assert [1, 2] == [1, 3]
@pytest.mark.skip
def test_skipped(): pass
@pytest.mark.xfail
def test_expected(): assert 0
@pytest.mark.xfail
def test_better_than_expected(): pass
@pytest.fixture
def broken():
    yield 1
    raise ValueError('at the end')
def test_end(broken): pass
def test_unknown(no_such_fixture): pass
class Old(unittest.TestCase):
    def test_parts(self):
        for n in range(3):
            with self.subTest(n=n): self.assertLess(n, 9)
";
    let run = dialog.run(source);
    // As pytest counts: one that fails at its end has passed as well.
    assert_eq!(counts(&run), [4, 1, 4, 3], "{run}");
    let failures = run["failures"].as_array().expect("a list");
    let short = |one: &Value| {
        ["test", "place", "message"].map(|field| one[field].as_str().expect("text").to_owned())
    };
    let wanted = [
        [
            "test_import.py",
            "test_import.py:1",
            "ModuleNotFoundError: No module named 'requests_that_is_not_there'",
        ],
        [
            "test_syntax.py",
            "test_syntax.py:2",
            "SyntaxError: invalid syntax",
        ],
        [
            "test_it.py::test_compares",
            "test_it.py:4",
            "assert [1, 2] == [1, 3]",
        ],
        [
            "test_it.py::test_end",
            "test_it.py:14",
            "ValueError: at the end",
        ],
        [
            "test_it.py::test_unknown",
            "test_it.py:16",
            "fixture 'no_such_fixture' not found",
        ],
    ];
    assert_eq!(failures.len(), wanted.len(), "{run}");
    for wanted in wanted {
        assert!(
            failures.iter().any(|one| short(one) == wanted),
            "{wanted:?}: {run}"
        );
    }
    for part in [
        "no package requests_that_is_not_there here",
        "its files were not put, or lie in another folder",
        "it cannot be installed",
    ] {
        assert!(has_note(&run, part), "{part}: {run}");
    }
    assert!(
        failures[1]["details"].to_string().contains("def f(:"),
        "{run}"
    );

    // Only some of them.
    let only = json!({ "tests": ["test_it.py"], "keyword": "good or compares" });
    assert_eq!(counts(&dialog.test(only)), [1, 1, 0, 0]);
    let first = json!({ "tests": ["test_it.py"], "stop_at_first": true });
    assert_eq!(counts(&dialog.test(first)), [1, 1, 0, 0]);
}

/// What was finished before is known, however it ends.
#[test]
fn a_test_that_does_not_end_is_named() {
    let Some(dialog) = ready() else { return };
    dialog.write("shop/pages.py", "def last():\n    while True: pass\n");
    let tests = |last: &str| {
        format!(
            "import json, os, signal, time\nfrom shop.pages import last\n\
             def test_good(): pass\ndef test_bad(): assert 1 == 2\n\
             def test_last():\n    {last}\ndef test_never(): pass\n"
        )
    };
    dialog.write("test_it.py", &tests("last()"));
    let run = dialog.test(json!({ "timeout_seconds": 5 }));
    assert_eq!(
        (&run["ended"], counts(&run)),
        (&json!("timeout"), [1, 1, 0, 0]),
        "{run}"
    );
    assert_eq!(run["unfinished"], "test_it.py::test_last");
    assert_eq!(run["failures"][0]["message"], "assert 1 == 2");
    // Without the many lines of pytest.
    let stopped = json!([
        "MainThread: shop/pages.py:2 in last",
        "MainThread: test_it.py:6 in test_last"
    ]);
    assert_eq!(run["stopped_at"], stopped);
    assert!(!run["stderr"].to_string().contains("Fatal"), "{run}");

    let ignore = "signal.signal(signal.SIGABRT, signal.SIG_IGN); last()";
    dialog.write("test_it.py", &tests(ignore));
    let run = dialog.test(json!({ "timeout_seconds": 5 }));
    assert_eq!(counts(&run), [1, 1, 0, 0], "{run}");
    assert_eq!(
        (&run["stopped_at"], &run["unfinished"]),
        (&json!([]), &json!("test_it.py::test_last"))
    );

    // It looks as if all went well.
    let run = dialog.run(&tests("os._exit(0)"));
    assert_eq!((&run["exit_code"], counts(&run)), (&json!(0), [1, 1, 0, 0]));
    assert_eq!(run["unfinished"], "test_it.py::test_last");
    assert!(has_note(&run, "ended before pytest did"), "{run}");
    let run = dialog.run(&tests("import ctypes; ctypes.string_at(0)"));
    assert_eq!(
        (&run["signal"], counts(&run)),
        (&json!("SIGSEGV"), [1, 1, 0, 0])
    );
    assert!(run["stderr"].to_string().contains("test_it.py"), "{run}");

    // Already when it is imported.
    dialog.write("test_it.py", "while True: pass\n");
    let run = dialog.test(json!({ "timeout_seconds": 5 }));
    assert_eq!(run["unfinished"], "test_it.py", "{run}");
}

#[test]
fn what_is_wrong_in_a_call_is_said() {
    let Some(dialog) = ready() else { return };
    let error = |arguments| {
        let reply = dialog.call("run_pytest", arguments);
        let message = reply.body["error"]["message"].as_str().unwrap_or_default();
        (reply.status, message.to_owned())
    };
    let (status, message) = error(json!({}));
    assert!(
        status == 422 && message.contains("No file was put yet"),
        "{message}"
    );
    dialog.write("tests/test_a.py", "def test_a(): pass\n");
    let (status, message) = error(json!({ "tests": ["tests/test_b.py::test_a"] }));
    assert_eq!(status, 422);
    assert_eq!(
        message,
        "there is no tests/test_b.py. Put so far: tests/test_a.py"
    );
    for arguments in [
        json!({ "tests": ["--pdb"] }),
        json!({ "tests": ["../tests"] }),
        json!({ "tests": ["/work/tests"] }),
        json!({ "tests": ["@tests/test_a.py"] }),
        json!({ "tests": ["::test_a"] }),
        json!({ "keyword": "-x" }),
        json!({ "keyword": "a\0" }),
        json!({ "timeout_seconds": 121 }),
    ] {
        assert_eq!(error(arguments.clone()).0, 400, "{arguments}");
    }
    // What only pytest knows is a result.
    assert_eq!(
        counts(&dialog.test(json!({ "tests": ["tests"], "keyword": "" }))),
        [1, 0, 0, 0]
    );
    let run = dialog.test(json!({ "tests": ["tests/test_a.py::test_b"] }));
    assert!(
        run["exit_code"] == 4 && has_note(&run, "stderr says why"),
        "{run}"
    );
    assert!(run["stderr"].to_string().contains("not found"), "{run}");
    let run = dialog.test(json!({ "keyword": "b and" }));
    assert!(
        run["exit_code"] == 4 && run["stderr"].to_string().contains("b and"),
        "{run}"
    );
    let run = dialog.test(json!({ "keyword": "nothing" }));
    assert!(
        run["exit_code"] == 5 && has_note(&run, "no test was found"),
        "{run}"
    );
}

/// Files with the names of modules that pytest and the plugin need.
#[test]
fn the_program_does_not_get_in_the_way_of_pytest() {
    let Some(dialog) = ready() else { return };
    for name in ["json.py", "re.py", "pluggy.py", "pytest.py"] {
        dialog.write(name, "raise SystemExit('I ran')\n");
    }
    let source = "\
import os, sys
def test_it():
    assert sys.path[0] == '/work' and os.getcwd() == '/work'
    assert os.read(0, 10) == b''
    open('new', 'w').close()
";
    let run = dialog.run(source);
    assert_eq!(counts(&run), [1, 0, 0, 0], "{run}");
    assert_eq!(run["files_left"], json!([{ "path": "new", "size": 0 }]));
    // pytest then gives the tests no other input by itself.
    dialog.write("pytest.ini", "[pytest]\naddopts = -s\n");
    let run = dialog.run(source);
    assert_eq!(counts(&run), [1, 0, 0, 0], "{run}");
}

/// The tests are in one process with the plugin. They can falsify the results,
/// and no more than that.
#[test]
fn hostile_results_are_cut() {
    let Some(dialog) = ready() else { return };
    let find = "\
import json, os, sys
def tell(data):
    plugin = sys.modules['__main__']
    plugin.REPORT.write(data)
    plugin.REPORT.flush()
";
    let source = format!(
        "{find}
def test_it():
    tell(b'\\n\\xff\\n[[[\\n' + b'[' * 15_000 + b'\\n{{\"count\": 7}}\\n{{\"missing\": true}}\\n')
    tell(b'{{\"at\": ' + b'\"' + b'x' * 9_000 + b'\"}}\\n')
    for n in range(50):
        one = dict(count='failed', test='x' * 999, place='y' * 999, message='z' * 999, details='v' * 9_999)
        tell(json.dumps(one).encode() + b'\\n')
    tell(b'{{\"count\": \"passed\", \"x\": \"' + b'x' * 30_000 + b'\"}}\\n')
    os._exit(0)
"
    );
    let run = dialog.run(&source);
    assert_eq!(
        (counts(&run), &run["exit_code"]),
        ([0, 50, 0, 0], &json!(0))
    );
    let failures = run["failures"].as_array().expect("a list");
    assert_eq!(failures.len(), 20);
    for (field, most) in [
        ("test", 300),
        ("place", 300),
        ("message", 500),
        ("details", 2_000),
    ] {
        assert_eq!(failures[19][field].as_str().map(str::len), Some(most));
    }
    assert!(has_note(&run, "failures has 20 of 50"), "{}", run["notes"]);
    assert_eq!(run["unfinished"].as_str().map(str::len), Some(300));

    // More than the service keeps. The program is not held up, and ends.
    let source = format!("{find}\ndef test_it():\n    for _ in range(50): tell(b'x' * 100_000)\n");
    let run = dialog.run(&source);
    assert_eq!(
        (&run["ended"], &run["exit_code"]),
        (&json!("exit"), &json!(0))
    );
    assert!(has_note(&run, "too many tests"), "{run}");
}

#[test]
fn long_texts_of_failures_are_cut() {
    let Some(dialog) = ready() else { return };
    let source = "\
import pytest
@pytest.mark.parametrize('n', range(30))
def test_it(n):
    print('o' * 100_000)
    raise ValueError('\\ud800' + 'e' * 100_000 + 'why')
";
    let run = dialog.run(source);
    assert_eq!(counts(&run), [0, 30, 0, 0]);
    let failures = run["failures"].as_array().expect("a list");
    assert_eq!(failures.len(), 20);
    let length = |field: &str| failures[0][field].as_str().expect("text").chars().count();
    assert!(length("message") <= 500 && length("details") <= 2_000);
    let details = failures[0]["details"].as_str().expect("text");
    assert!(details.starts_with("test_it.py:5: in test_it"), "{details}");
    // The reason is at its end, and the output after it.
    assert!(
        details.contains("eeewhy\n--- Captured stdout call\nooo"),
        "{details}"
    );
}

#[test]
fn without_pytest_this_is_said() {
    let bwrap = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/programs/without-packages.sh"
    );
    let Some(dialog) = with(bwrap.as_ref()) else {
        return;
    };
    dialog.write("test_it.py", "def test_it(): pass\n");
    let reply = dialog.call("run_pytest", json!({}));
    assert_eq!(reply.error(), (424, "missing"));
    assert!(reply.body.to_string().contains("pytest is not on"));
}

#[test]
fn tests_find_imports_in_src() {
    let Some(dialog) = ready() else { return };
    dialog.write("src/shop/__init__.py", "#");
    dialog.write("src/shop/cart.py", "def total(all): return sum(all)\n");
    // pytest itself is loaded before, and needs its own.
    for name in ["json.py", "re.py", "pluggy.py", "pytest.py"] {
        dialog.write(&format!("src/{name}"), "raise SystemExit('I ran')\n");
    }
    let source = "\
import sys
from shop.cart import total
def test_it():
    assert total([1, 2]) == 3
    at = sys.path.index('/work')
    assert sys.path[at + 1] == '/work/src'
";
    dialog.write("tests/test_cart.py", source);
    let run = dialog.test(json!({}));
    assert_eq!(counts(&run), [1, 0, 0, 0], "{run}");

    // As a package, it is none of the places.
    dialog.write("src/__init__.py", "#");
    dialog.write(
        "tests/test_cart.py",
        "import sys\nfrom src.shop.cart import total\n\
         def test_it(): assert '/work/src' not in sys.path\n",
    );
    let run = dialog.test(json!({}));
    assert_eq!(counts(&run), [1, 0, 0, 0], "{run}");
}

#[test]
fn a_note_says_how_tests_find_a_module() {
    let Some(dialog) = ready() else { return };
    dialog.write("services/billing/shop/cart.py", "one = 1\n");
    let test = "from shop.cart import one\ndef test_it(): assert one == 1\n";
    dialog.write("services/billing/tests/test_cart.py", test);
    let is_told = |run: &Value| {
        has_note(
            run,
            "shop is in the program, in services/billing, and was not found",
        ) && has_note(
            run,
            "set PYTHONPATH in environment_vars of run_python. For tests, use module: pytest there",
        )
    };
    let run = dialog.test(json!({}));
    assert!(counts(&run) == [0, 0, 1, 0] && is_told(&run), "{run}");
    let arguments = json!({
        "module": "pytest", "environment_vars": { "PYTHONPATH": "services/billing" },
    });
    let run = result(&dialog.call("run_python", arguments));
    assert!(
        run["exit_code"] == 0 && run["stdout"].to_string().contains("1 passed"),
        "{run}"
    );

    // pytest then does not begin, and says it only in its output.
    dialog.write("services/billing/tests/conftest.py", "import shop.cart\n");
    let run = dialog.test(json!({ "tests": ["services/billing/tests"] }));
    assert!(run["exit_code"] == 4 && is_told(&run), "{run}");
}
