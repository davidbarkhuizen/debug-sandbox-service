//! The box `python`, as a client sees it.

#[path = "common/here.rs"]
mod here;
#[path = "common/http.rs"]
mod http;

use std::fs;
use std::path::PathBuf;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use debug_sandbox_service::contexts::Limits;
use debug_sandbox_service::http::Patience;
use debug_sandbox_service::tools::table::TOOLBOXES;
use here::Here;
use http::{Reply, new_id};
use serde_json::{Value, json};

struct Dialog {
    here: Here,
    context: String,
}

fn start() -> Dialog {
    let here = Here::start(TOOLBOXES, Patience::default(), Limits::default());
    let context = here.context();
    Dialog { here, context }
}

/// As yoke sends a file, for its path.
fn file(path: &str, content: impl AsRef<[u8]>) -> Value {
    let name = path.rsplit('/').next();
    json!({ "name": name, "base64": BASE64_STANDARD.encode(content) })
}

impl Dialog {
    fn call(&self, tool: &str, arguments: Value) -> Reply {
        let client = &self.here.client;
        client.call(tool, &self.context, &new_id(), &arguments)
    }

    fn put(&self, arguments: Value) -> Reply {
        self.call("put_python_files", arguments)
    }

    /// Where the service has the files of this context.
    fn folder(&self) -> PathBuf {
        let inside = |path: PathBuf| {
            let all = fs::read_dir(path).expect("a folder");
            let mut all = all.map(|entry| entry.expect("an entry").path());
            all.find(|path| path.is_dir()).expect("one")
        };
        inside(inside(self.here.parent.path().to_owned()))
    }
}

/// What a model reads.
fn result(reply: &Reply) -> Value {
    assert_eq!(reply.status, 200, "{reply:?}");
    let text = reply.body["text"].as_str().expect("a text");
    serde_json::from_str(text).expect("JSON")
}

#[test]
fn files_come_into_folders() {
    let dialog = start();
    let reply = dialog.put(json!({
        "folder": "shop",
        "files": [file("src/shop/__init__.py", ""), file("src/shop/cart.py", "one = 1\n")],
    }));
    let all = json!(["shop/__init__.py", "shop/cart.py"]);
    assert_eq!(
        result(&reply),
        json!({ "put": all, "all_files": all, "file_count": 2 })
    );
    assert!(reply.body.get("notes").is_none());

    // At the top, and not text.
    let bytes: Vec<u8> = (0..=255).collect();
    let reply = dialog.put(json!({ "files": [file("data/all.bin", &bytes)] }));
    assert_eq!(result(&reply)["put"], json!(["all.bin"]));
    let arguments = json!({ "path": "shop/cart.py", "source_code": "zwölf = 12\n" });
    let reply = dialog.call("write_python_file", arguments);
    let all = json!(["all.bin", "shop/__init__.py", "shop/cart.py"]);
    let wanted = json!({ "put": ["shop/cart.py"], "all_files": all, "file_count": 3 });
    assert_eq!(result(&reply), wanted);

    let folder = dialog.folder();
    assert_eq!(fs::read(folder.join("all.bin")).expect("it"), bytes);
    let source = fs::read_to_string(folder.join("shop/cart.py")).expect("it");
    assert_eq!(source, "zwölf = 12\n");

    let reply = dialog.put(json!({ "files": [file("a.py", "")], "start_empty": true }));
    assert_eq!(result(&reply)["all_files"], json!(["a.py"]));
    assert!(!folder.join("shop").exists());
}

#[test]
fn what_start_empty_deleted_is_said() {
    let dialog = start();
    let notes = |reply: &Reply| reply.body.get("notes").cloned().unwrap_or_default();
    let cart = json!([file("shop/cart.py", "")]);
    let test = json!([file("tests/test_cart.py", "")]);
    // Nothing was there, or all of it was put again.
    for _ in 0..2 {
        let arguments = json!({ "files": cart, "folder": "shop", "start_empty": true });
        assert_eq!(notes(&dialog.put(arguments)), Value::Null);
    }
    let arguments = json!({ "files": test, "folder": "tests", "start_empty": true });
    let note = notes(&dialog.put(arguments));
    let wanted = "start_empty deleted files that were there, 1 in all: shop/cart.py. Put again \
                  what the program still needs. A further call for another folder must not have \
                  start_empty";
    assert_eq!(note, json!([wanted]));
    // Nothing is deleted without it.
    let arguments = json!({ "files": cart, "folder": "shop" });
    assert_eq!(notes(&dialog.put(arguments)), Value::Null);

    let many: Vec<_> = (0..6).map(|number| file(&number.to_string(), "")).collect();
    result(&dialog.put(json!({ "files": many, "folder": "data" })));
    let arguments = json!({ "files": cart, "folder": "shop", "start_empty": true });
    let note = notes(&dialog.put(arguments)).to_string();
    let wanted = "7 in all: data/0, data/1, data/2, data/3, data/4, and more. Put";
    assert!(note.contains(wanted), "{note}");
}

#[test]
fn files_of_a_package_at_the_top_are_noticed() {
    let dialog = start();
    let is_noticed = |arguments: Value| {
        let notes = dialog.put(arguments).body["notes"].to_string();
        notes.contains("lie in the top folder now")
    };
    let package = ["shop/__init__.py", "shop/cart.py", "tests/test_cart.py"];
    let package = package.map(|path| file(path, ""));
    assert!(is_noticed(json!({ "files": package })));
    assert!(!is_noticed(json!({ "files": package, "folder": "shop" })));
    // Right as it is, also if an __init__.py is there from before.
    let flat = ["main.py", "cart.py", "test_cart.py", "conftest.py"];
    let flat = flat.map(|path| file(path, ""));
    assert!(!is_noticed(json!({ "files": flat })));
}

/// A model reads the beginning best.
#[test]
fn the_description_begins_with_the_folders() {
    let dialog = start();
    let info = dialog.here.client.get("/v1/info").body;
    let tool = &info["tools"][0];
    let text = tool["description"].as_str().expect("a text");
    let places = [
        "one call for each folder",
        "folder: shop, and one with folder: tests",
        "start_empty deletes everything",
        "only in the first call",
        "Put sources",
    ];
    let places = places.map(|part| text.find(part).expect(part));
    assert!(places.is_sorted(), "{text}");
    let about = |name: &str| tool["parameters"]["properties"][name]["description"].to_string();
    assert!(about("folder").contains("one folder for all files of this call"));
    assert!(about("start_empty").contains("Only for the first of several calls"));
}

#[test]
fn what_is_not_possible_changes_nothing() {
    let dialog = start();
    result(&dialog.put(json!({ "files": [file("main.py", "")] })));
    let good = file("good.py", "");
    let wrong = (400, "invalid_request");
    for (arguments, error) in [
        (json!({}), wrong),
        (json!({ "files": [] }), wrong),
        (json!({ "files": ["main.py"] }), wrong),
        (json!({ "files": [good], "folders": "a" }), wrong),
        (json!({ "files": [good], "start_empty": "yes" }), wrong),
        (json!({ "files": [good, file("other/good.py", "")] }), wrong),
        (
            json!({ "files": [good, { "name": "../a.py", "base64": "" }] }),
            wrong,
        ),
        (
            json!({ "files": [good, { "name": "/a.py", "base64": "" }] }),
            wrong,
        ),
        (
            json!({ "files": [good, { "name": "a/b.py", "base64": "" }] }),
            wrong,
        ),
        (json!({ "files": [good, file(".env", "")] }), wrong),
        (json!({ "files": [good, file("my file.py", "")] }), wrong),
        (
            json!({ "files": [good, { "name": "", "base64": "" }] }),
            wrong,
        ),
        (
            json!({ "files": [good, { "name": "a.py", "base64": "!" }] }),
            wrong,
        ),
        (json!({ "files": [good], "folder": ".." }), wrong),
        (json!({ "files": [good], "folder": "/shop" }), wrong),
        (json!({ "files": [good], "folder": "shop/" }), wrong),
        (json!({ "files": [good], "folder": "main.py" }), wrong),
        (
            json!({ "files": [good], "folder": (["a"; 10].join("/")) }),
            wrong,
        ),
        (
            json!({ "files": [good, file("large", vec![0; 16_000_001])], "start_empty": true }),
            (413, "too_large"),
        ),
    ] {
        let short = format!("{arguments:.300}");
        let reply = dialog.put(arguments);
        assert_eq!(reply.error(), error, "{short}");
        let message = reply.body["error"]["message"].as_str().expect("one");
        assert!(!message.contains("good"), "{message}");
    }
    let reply = dialog.put(json!({ "files": [good], "folder": ".." }));
    let message = reply.body["error"]["message"].as_str().expect("one");
    assert!(message.starts_with("folder is not possible"), "{message}");
    for (path, source) in [
        ("../a.py", ""),
        ("/work/a.py", ""),
        ("", ""),
        ("main.py/a.py", ""),
        ("a.py", &*"x".repeat(64_001)),
    ] {
        let arguments = json!({ "path": path, "source_code": source });
        let reply = dialog.call("write_python_file", arguments);
        assert_eq!(reply.error(), wrong, "{path}");
    }
    // A mistake of the model, and its files are still there.
    let arguments = json!({ "path": "a.py", "source_code": "x".repeat(64_000) });
    let reply = dialog.call("write_python_file", arguments);
    assert_eq!(result(&reply)["all_files"], json!(["a.py", "main.py"]));
}

#[test]
fn contexts_do_not_share_files() {
    let dialog = start();
    result(&dialog.put(json!({ "files": [file("main.py", "")] })));
    let other = dialog.here.context();
    let arguments = json!({ "files": [file("other.py", "")] });
    let reply = dialog
        .here
        .client
        .call("put_python_files", &other, &new_id(), &arguments);
    assert_eq!(result(&reply)["all_files"], json!(["other.py"]));
}

#[test]
fn a_long_list_is_cut() {
    let dialog = start();
    let mut last = Value::Null;
    for folder in 0..4 {
        let files = (0..32).map(|number| file(&number.to_string(), ""));
        let files: Vec<_> = files.collect();
        let reply = dialog.put(json!({ "folder": folder.to_string(), "files": files }));
        assert_eq!(reply.body.get("notes").is_some(), folder == 3);
        last = result(&reply);
    }
    assert_eq!(last["file_count"], 128);
    assert_eq!(last["all_files"].as_array().map(Vec::len), Some(100));
    assert_eq!(last["put"].as_array().map(Vec::len), Some(32));
}

#[test]
fn without_a_sandbox_nothing_runs() {
    let dialog = start();
    result(&dialog.put(json!({ "files": [file("main.py", "")] })));
    for (tool, arguments) in [
        ("run_python", json!({ "script_path": "main.py" })),
        ("list_python_packages", json!({})),
        ("check_python_code", json!({})),
        ("run_pytest", json!({})),
    ] {
        assert_eq!(
            dialog.call(tool, arguments).error(),
            (424, "missing"),
            "{tool}"
        );
    }
}

/// yoke asks its user by `runs`, and sends files by `files`.
#[test]
fn it_is_said_what_the_tools_do() {
    let dialog = start();
    let info = dialog.here.client.get("/v1/info").body;
    let uses = info["tools"].as_array().expect("tools").iter();
    let uses: Vec<_> = uses
        .map(|tool| json!([tool["name"], tool["uses"]]))
        .collect();
    let wanted = [
        json!(["put_python_files", { "returns": "private", "files": ["files"] }]),
        json!(["write_python_file", { "returns": "private" }]),
        json!(["check_python_code", { "returns": "private" }]),
        json!(["run_python", { "returns": "private", "runs": true }]),
        json!(["run_pytest", { "returns": "private", "runs": true }]),
        json!(["list_python_packages", { "returns": "private" }]),
    ];
    assert_eq!(uses, wanted);
    for tool in TOOLBOXES.iter().flat_map(|toolbox| toolbox.tools) {
        let starts_python = tool.needs == ["python3"];
        assert!(starts_python || tool.needs.is_empty());
        assert_eq!(tool.job, starts_python, "{}", tool.name);
    }
    let path = &info["tools"][1]["parameters"]["properties"]["path"];
    assert_eq!(path["type"], "string");
    assert_eq!(
        info["tools"][1]["parameters"]["required"],
        json!(["path", "source_code"])
    );
}
