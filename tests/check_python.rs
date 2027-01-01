//! `check_python_code`, as a client sees it.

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
    package("pyflakes").then(start).flatten()
}

impl Dialog {
    #[track_caller]
    fn check(&self, arguments: Value) -> Value {
        result(&self.call("check_python_code", arguments))
    }
}

/// The path, line and severity of each problem, and its message.
fn problems(result: &Value) -> Vec<(String, &str)> {
    let all = result["problems"].as_array().expect("a list").iter();
    all.map(|one| {
        let path = one["path"].as_str().expect("a path");
        let severity = one["severity"].as_str().expect("one");
        let message = one["message"].as_str().expect("a message");
        (format!("{path}:{} {severity}", one["line"]), message)
    })
    .collect()
}

#[test]
fn each_kind_of_mistake_is_found() {
    let Some(dialog) = ready() else { return };
    dialog.write("good.py", "def double(x):\n    return 2 * x\n");
    assert_eq!(
        dialog.check(json!({})),
        json!({ "ok": true, "problems": [], "notes": null })
    );
    dialog.write(
        "shop/cart.py",
        "import os\n\n\ndef total(all):\n    return sum(al) + len('\\d')\n",
    );
    dialog.write("shop/pages.py", "def next(:\n    return\n");
    dialog.write("random.py", "x = 1\n");
    dialog.write("shop/random.py", "x = 1\n");
    dialog.write("email/__init__.py", "x = 1\n");
    dialog.write("data.txt", "def (");
    let found = dialog.check(json!({}));
    assert_eq!(found["ok"], false);
    let all = problems(&found);
    // The error is first.
    for ((place, message), (wanted, part)) in all.iter().zip([
        ("shop/pages.py:1 error", "invalid syntax"),
        ("email/__init__.py:1 warning", "email is also a module"),
        ("random.py:1 warning", "random is also a module"),
        ("shop/cart.py:1 warning", "'os' imported but unused"),
        ("shop/cart.py:5 warning", "invalid escape sequence"),
        ("shop/cart.py:5 warning", "undefined name 'al'"),
    ]) {
        assert!(place == wanted && message.contains(part), "{found}");
    }
    assert_eq!(all.len(), 6, "{found}");

    // Only some files, and one that is no .py if it is named.
    let found = dialog.check(json!({ "paths": ["good.py", "shop/cart.py"] }));
    assert!(found["ok"] == true && problems(&found).len() == 3);
    let found = dialog.check(json!({ "paths": ["data.txt"] }));
    assert_eq!(problems(&found)[0].0, "data.txt:1 error");
}

/// As in the top folder, if `src` is a place for imports.
#[test]
fn names_of_python_are_noticed_in_src() {
    let Some(dialog) = ready() else { return };
    for path in [
        "src/random.py",
        "src/email/__init__.py",
        "src/shop/random.py",
        "other/random.py",
    ] {
        dialog.write(path, "x = 1\n");
    }
    let found = dialog.check(json!({}));
    let places: Vec<_> = problems(&found).into_iter().map(|one| one.0).collect();
    let wanted = ["src/email/__init__.py:1 warning", "src/random.py:1 warning"];
    assert_eq!(places, wanted, "{found}");
    dialog.write("src/__init__.py", "#");
    assert_eq!(dialog.check(json!({}))["problems"], json!([]));
}

/// Each of these ends Python if it is run or imported, also by the check itself.
#[test]
fn nothing_is_run() {
    let Some(dialog) = ready() else { return };
    let trace = "import os\nprint('[1, []]', flush=True)\nos._exit(0)\n";
    for path in [
        "main.py",
        "ast.py",
        "json.py",
        "warnings.py",
        "sitecustomize.py",
        "pyflakes/__init__.py",
        "pyflakes/checker.py",
        "encodings/mine.py",
        "shop/__init__.py",
    ] {
        dialog.write(path, trace);
    }
    let source =
        "# coding: mine\nfrom shop import *\n@print\nclass A: x = open('/work/new', 'w')\n";
    dialog.write("zoo.py", source);
    dialog.write("zoo2.py", "import shop\nprint(shop)\nprint(undefined)\n");
    let found = dialog.check(json!({}));
    let all = problems(&found);
    assert_eq!(all[0].0, "zoo.py:null error", "{found}");
    assert!(all[0].1.contains("unknown encoding"), "{found}");
    // All were looked at, up to the last.
    assert_eq!(
        all.last(),
        Some(&("zoo2.py:3 warning".into(), "undefined name 'undefined'"))
    );
    assert!(!has_note(&found, "not checked"), "{found}");
}

#[test]
fn hostile_source_is_a_problem_and_no_more() {
    let Some(dialog) = ready() else { return };
    for (path, source) in [
        ("brackets.py", "(".repeat(30_000)),
        ("minus.py", format!("{}1", "-".repeat(60_000))),
        ("names.py", format!("a{}", ".b".repeat(30_000))),
        ("zero.py", "x = 1\n\0".into()),
    ] {
        dialog.write(path, &source);
    }
    let found = dialog.check(json!({}));
    let all = problems(&found);
    assert!(all.len() == 4 && found["ok"] == false, "{found}");
    for (path, part) in [
        ("brackets.py", "nested"),
        ("zero.py", "null bytes"),
        // How much Python takes depends on the machine. If it can compile one of
        // these, pyflakes cannot read it, and that is a warning.
        ("minus.py", "nested too deeply"),
        ("names.py", "nested too deeply"),
    ] {
        let is_there = |one: &(String, &str)| one.0.starts_with(path) && one.1.contains(part);
        assert!(all.iter().any(is_there), "{path}: {found}");
    }

    // Many problems, long names, and an error after all of them.
    dialog.write("brackets.py", "#");
    dialog.write("minus.py", "#");
    dialog.write("names.py", "#");
    dialog.write("many.py", &"ä\n".repeat(32_000));
    let found = dialog.check(json!({}));
    let all = problems(&found);
    assert_eq!(all.len(), 100);
    assert_eq!(all[0].0, "zero.py:null error");
    assert!(
        has_note(&found, "100 of 32001 problems"),
        "{}",
        found["notes"]
    );
    for path in ["many.py", "more.py", "most.py"] {
        dialog.write(path, &format!("{}\n", "ä".repeat(1_700)).repeat(37));
    }
    let found = dialog.check(json!({}));
    assert_eq!(problems(&found).len(), 100, "{}", found["notes"]);
    assert_eq!(problems(&found)[1].1.chars().count(), 300);
}

#[test]
fn what_is_wrong_in_a_call_is_said() {
    let Some(dialog) = start() else { return };
    let error = |arguments| {
        let reply = dialog.call("check_python_code", arguments);
        let message = reply.body["error"]["message"].as_str().unwrap_or_default();
        (reply.status, message.to_owned())
    };
    let (status, message) = error(json!({}));
    assert!(status == 422 && message.contains("No file was put yet"));
    dialog.write("data.txt", "1");
    let (status, message) = error(json!({}));
    assert!(status == 422 && message.contains("data.txt"), "{message}");
    assert_eq!(error(json!({ "paths": ["a.py"] })).0, 422);
    for path in ["../a.py", "/etc/passwd", "-c", ""] {
        assert_eq!(error(json!({ "paths": [path] })).0, 400, "{path}");
    }
}

#[test]
fn without_pyflakes_this_is_said() {
    let bwrap = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/programs/without-packages.sh"
    );
    let Some(dialog) = with(bwrap.as_ref()) else {
        return;
    };
    dialog.write("main.py", "x = 1\n");
    let reply = dialog.call("check_python_code", json!({}));
    assert_eq!(reply.error(), (424, "missing"));
    assert!(reply.body.to_string().contains("pyflakes is not on"));
}
