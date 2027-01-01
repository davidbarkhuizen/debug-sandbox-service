//! A context in which programs run, as a client has it.
#![allow(dead_code, reason = "not all tests use all of it")]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use debug_sandbox_service::sandbox::{BWRAP, Spawner};
use debug_sandbox_service::tools::table::TOOLBOXES;
use serde_json::{Value, json};

use crate::common::{all_together, groups, program, spawner_with};
use crate::here::Here;
use crate::http::{Reply, new_id};

pub struct Dialog {
    // It ends first.
    pub here: Here,
    pub context: String,
    pub group: PathBuf,
    _spawner: Arc<Spawner>,
}

/// `None` if nothing can run here.
pub fn start() -> Option<Dialog> {
    with(Path::new(BWRAP))
}

/// With another program in the place of `bwrap`.
pub fn with(bwrap: &Path) -> Option<Dialog> {
    program("bwrap")?;
    program("python3")?;
    let groups = groups(all_together())?;
    let group = groups.path().to_owned();
    let spawner = Arc::new(spawner_with(bwrap, groups));
    let here = Here::running(TOOLBOXES, Arc::downgrade(&spawner));
    let context = here.context();
    Some(Dialog {
        here,
        context,
        group,
        _spawner: spawner,
    })
}

impl Dialog {
    pub fn call(&self, tool: &str, arguments: Value) -> Reply {
        let client = &self.here.client;
        client.call(tool, &self.context, &new_id(), &arguments)
    }

    pub fn write(&self, path: &str, source: &str) {
        let arguments = json!({ "path": path, "source_code": source });
        let reply = self.call("write_python_file", arguments);
        assert_eq!(reply.status, 200, "{reply:?}");
    }
}

/// What a model reads, with the notes.
#[track_caller]
pub fn result(reply: &Reply) -> Value {
    assert_eq!(reply.status, 200, "{reply:?}");
    let text = reply.body["text"].as_str().expect("a text");
    assert!(text.chars().count() <= 1_000_000);
    let mut result: Value = serde_json::from_str(text).expect("JSON");
    result["notes"] = reply.body["notes"].clone();
    result
}

pub fn has_note(result: &Value, text: &str) -> bool {
    result["notes"].to_string().contains(text)
}
