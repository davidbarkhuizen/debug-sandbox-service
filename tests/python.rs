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

/// As yoke sends a file.
fn file(path: &str, content: impl AsRef<[u8]>) -> Value {
    json!({ "path": path, "base64": BASE64_STANDARD.encode(content) })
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

fn notes(reply: &Reply) -> Value {
    reply.body.get("notes").cloned().unwrap_or_default()
}

/// The first call that a model makes by itself, in both trees.
#[test]
fn files_keep_their_paths() {
    for cart in ["shop/cart.py", "src/shop/cart.py"] {
        let dialog = start();
        let package = cart.replace("cart.py", "");
        let all = [
            format!("{package}__init__.py"),
            cart.to_owned(),
            format!("{package}pages.py"),
            "tests/test_cart.py".to_owned(),
        ];
        let files = all.each_ref().map(|path| file(path, path));
        let reply = dialog.put(json!({ "files": files }));
        assert_eq!(
            result(&reply),
            json!({ "put": all, "all_files": all, "file_count": 4 })
        );
        assert_eq!(notes(&reply), Value::Null);
        for path in all {
            let content = fs::read_to_string(dialog.folder().join(&path));
            assert_eq!(content.expect("it"), path);
        }
    }
}

#[test]
fn files_are_replaced_and_deleted() {
    let dialog = start();
    // Not text, and two that differ only by a large letter.
    let bytes: Vec<u8> = (0..=255).collect();
    let files = [
        file("data/all.bin", &bytes),
        file("Shop/cart.py", ""),
        file("shop/cart.py", "one = 1\n"),
    ];
    result(&dialog.put(json!({ "files": files })));
    let arguments = json!({ "path": "shop/cart.py", "source_code": "zwölf = 12\n" });
    let reply = dialog.call("write_python_file", arguments);
    let all = json!(["Shop/cart.py", "data/all.bin", "shop/cart.py"]);
    let wanted = json!({ "put": ["shop/cart.py"], "all_files": all, "file_count": 3 });
    assert_eq!(result(&reply), wanted);

    let folder = dialog.folder();
    assert_eq!(fs::read(folder.join("data/all.bin")).expect("it"), bytes);
    let source = |path: &str| fs::read_to_string(folder.join(path)).expect("it");
    assert_eq!(source("shop/cart.py"), "zwölf = 12\n");
    assert_eq!(source("Shop/cart.py"), "");

    let reply = dialog.put(json!({ "files": [file("a.py", "")], "start_empty": true }));
    assert_eq!(result(&reply)["all_files"], json!(["a.py"]));
    assert!(!folder.join("shop").exists());
}

#[test]
fn what_start_empty_deleted_is_said() {
    let dialog = start();
    let cart = json!([file("shop/cart.py", "")]);
    let test = json!([file("tests/test_cart.py", "")]);
    // Nothing was there, or all of it was put again.
    for _ in 0..2 {
        let arguments = json!({ "files": cart, "start_empty": true });
        assert_eq!(notes(&dialog.put(arguments)), Value::Null);
    }
    let arguments = json!({ "files": test, "start_empty": true });
    let wanted = "start_empty deleted files that were there, 1 in all: shop/cart.py. Put again \
                  what the program still needs. A further call must not have start_empty";
    assert_eq!(notes(&dialog.put(arguments)), json!([wanted]));
    // Nothing is deleted without it.
    assert_eq!(notes(&dialog.put(json!({ "files": cart }))), Value::Null);

    // A client can cut a note after 300 characters, and the end says what to do.
    for (folder, named) in [(4, 5), (40, 3), (99, 1), (899, 0)] {
        let folder = vec!["d".repeat(99); folder / 100 + 1].join("/")[..folder].to_owned();
        let paths = (0..6).map(|number| format!("{folder}/{number}"));
        let paths: Vec<_> = paths.collect();
        let many: Vec<_> = paths.iter().map(|path| file(path, "")).collect();
        result(&dialog.put(json!({ "files": many, "start_empty": true })));
        let note = notes(&dialog.put(json!({ "files": cart, "start_empty": true })));
        let note = note[0].as_str().expect("one");
        let names = match named {
            0 => "their paths are long".to_owned(),
            named => format!("{}, and more", paths[..named].join(", ")),
        };
        assert!(note.contains(&format!("6 in all: {names}. Put")), "{note}");
        assert!(note.ends_with("must not have start_empty") && note.len() <= 300);
    }
}

/// The words that a model goes by.
#[test]
fn the_descriptions_say_that_paths_are_kept() {
    let dialog = start();
    let info = dialog.here.client.get("/v1/info").body;
    let tool = |name: &str| {
        let all = info["tools"].as_array().expect("tools");
        all.iter().find(|tool| tool["name"] == name).expect("it")
    };
    let put = tool("put_python_files");
    let wanted = "Copies files of the workspace into the Python program. They keep their paths: \
                  shop/cart.py is shop/cart.py there too. So name the files of all folders in one \
                  call: sources, tests,";
    let text = put["description"].as_str().expect("a text");
    assert!(text.starts_with(wanted), "{text}");
    let arguments = put["parameters"]["properties"].as_object().expect("some");
    assert_eq!(
        arguments.keys().collect::<Vec<_>>(),
        ["files", "start_empty"]
    );
    assert_eq!(
        arguments["files"]["description"],
        "Paths of files in the workspace, and not of folders. 1 to 100"
    );
    // Each says where imports are looked for.
    let run = &tool("run_python")["parameters"]["properties"];
    for (text, places) in [
        (&put["description"], "in the top folder and in src"),
        (
            &run["script_path"]["description"],
            "in the folder of this file and in src",
        ),
        (
            &run["module"]["description"],
            "in the top folder and in src",
        ),
        (
            &tool("run_pytest")["description"],
            "in the top folder of the program and in src",
        ),
    ] {
        assert!(text.to_string().contains(places), "{text}");
    }
}

#[test]
fn what_is_not_possible_changes_nothing() {
    let dialog = start();
    result(&dialog.put(json!({ "files": [file("main.py", ""), file("old/a.py", "")] })));
    let good = file("good.py", "");
    let wrong = (400, "invalid_request");
    for (arguments, error) in [
        (json!({}), wrong),
        (json!({ "files": [] }), wrong),
        (json!({ "files": ["main.py"] }), wrong),
        (json!({ "files": [good], "folder": "shop" }), wrong),
        (json!({ "files": [good], "start_empty": "yes" }), wrong),
        (json!({ "files": [good, good], "start_empty": true }), wrong),
        (
            json!({ "files": [{ "name": "good.py", "base64": "" }] }),
            wrong,
        ),
        (
            json!({ "files": [good, { "path": "a.py", "base64": "!" }] }),
            wrong,
        ),
        // Both a file and a folder: in one call, and with one from before.
        (
            json!({ "files": [good, file("shop", ""), file("shop/a.py", "")], "start_empty": true }),
            wrong,
        ),
        (json!({ "files": [good, file("main.py/a.py", "")] }), wrong),
        (json!({ "files": [good, file("old", "")] }), wrong),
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
    // The service trusts no client to have looked at the paths.
    for path in [
        "",
        "../a.py",
        "a/../b.py",
        "..",
        "/etc/a",
        "/a.py",
        "a//b.py",
        "a/",
        "./a.py",
        "a/./b.py",
        ".env",
        "a/.git/config",
        "-c",
        "a/-c",
        "my file.py",
        "my app/a.py",
        "a\\b.py",
        "a\nb.py",
        "a.py\n",
        "a\0.py",
        "\u{7f}",
        "ä/a.py",
        &"a".repeat(101),
        &["a"; 11].join("/"),
    ] {
        let arguments = json!({ "files": [good, file(path, "")], "start_empty": true });
        let reply = dialog.put(arguments);
        assert_eq!(reply.error(), wrong, "{path:?}");
        // It names its place, and not the path.
        let message = reply.body["error"]["message"].as_str().expect("one");
        let begin = "the path of file 2 is not possible. Paths have at most 10 parts";
        assert!(message.starts_with(begin), "{message}");
    }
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
    assert_eq!(
        result(&reply)["all_files"],
        json!(["a.py", "main.py", "old/a.py"])
    );
    assert!(!dialog.folder().join("good.py").exists());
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
fn a_call_has_up_to_100_files() {
    let dialog = start();
    // The longest paths that there can be. An answer has up to 1,000,000
    // characters, and this one names each file twice.
    let folder = vec!["x".repeat(100); 9].join("/");
    let path = |number: usize| format!("{folder}/{number:0>100}");
    let files = |numbers: std::ops::Range<usize>| -> Vec<_> {
        numbers.map(|number| file(&path(number), "")).collect()
    };
    let reply = dialog.put(json!({ "files": files(0..101) }));
    assert_eq!(reply.error(), (400, "invalid_request"));
    let message = reply.body["error"]["message"].as_str().expect("one");
    assert_eq!(message, "files has to be a list of 1 to 100 files");

    let reply = dialog.put(json!({ "files": files(0..100) }));
    assert_eq!(notes(&reply), Value::Null);
    assert_eq!(result(&reply)["file_count"], 100);
    let reply = dialog.put(json!({ "files": files(100..200) }));
    assert_eq!(notes(&reply), json!(["all_files has only the first 100"]));
    let text = reply.body["text"].as_str().expect("a text");
    assert!((200_000..1_000_000).contains(&text.len()), "{}", text.len());
    let last = result(&reply);
    assert_eq!(last["file_count"], 200);
    assert_eq!(last["put"][99], path(199));
    assert_eq!(last["all_files"].as_array().map(Vec::len), Some(100));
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
