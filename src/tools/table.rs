//! What there is to say of each tool. `GET /v1/info` is made from it.

use serde_json::{Map, Value, json};

use crate::VERSION;
use crate::errors::Error;
use crate::files::Folder;
use crate::stop::Stop;

/// The version of the common interface.
pub const INTERFACE: u32 = 1;

pub const NAME: &str = "debug-sandbox-service";

/// A group of tools that the user of a client turns on by its name.
#[derive(Debug)]
pub struct Toolbox {
    pub name: &'static str,
    pub purpose: &'static str,
    pub tools: &'static [Tool],
}

#[derive(Debug)]
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    /// The JSON schema of each argument.
    pub arguments: fn() -> Value,
    pub required: &'static [&'static str],
    /// It starts programs of a client or moves one on, so the user is asked.
    pub runs: bool,
    /// It starts a sandbox, and there are only so many at once.
    pub job: bool,
    /// The programs of the system without which it does not work.
    pub needs: &'static [&'static str],
    /// The longest that a call can take.
    pub seconds: u32,
    pub call: fn(&mut Work) -> Result<Answer, Error>,
}

/// What a call gets.
#[derive(Debug)]
pub struct Work<'a> {
    pub arguments: &'a Map<String, Value>,
    /// The files of the context.
    pub folder: &'a mut Folder,
    /// A tool has to end soon after it was asked to stop. Its answer does not
    /// count then.
    pub stop: &'a Stop,
}

/// What came of a call.
#[derive(Debug, Default)]
pub struct Answer {
    pub text: String,
    /// What a model has to know about the text: what was cut off or failed.
    pub notes: Vec<String>,
}

/// All that the service has. There is no tool yet.
pub const TOOLBOXES: &[Toolbox] = &[];

pub fn find(toolboxes: &'static [Toolbox], name: &str) -> Option<&'static Tool> {
    let mut all = toolboxes.iter().flat_map(|toolbox| toolbox.tools);
    all.find(|tool| tool.name == name)
}

/// What the service says of itself.
pub fn info(toolboxes: &[Toolbox], problems: &[String]) -> Value {
    let boxes = toolboxes
        .iter()
        .map(|toolbox| json!({ "name": toolbox.name, "purpose": toolbox.purpose }));
    let tools = toolboxes
        .iter()
        .flat_map(|toolbox| toolbox.tools.iter().map(|tool| tool.to_json(toolbox.name)));
    json!({
        "interface": INTERFACE,
        "name": NAME,
        "version": VERSION,
        "context": true,
        "boxes": boxes.collect::<Vec<_>>(),
        "tools": tools.collect::<Vec<_>>(),
        "problems": problems,
    })
}

impl Tool {
    fn to_json(&self, toolbox: &str) -> Value {
        // What a program writes can have something of the user's sources in it.
        let mut uses = json!({ "returns": "private" });
        if self.runs {
            uses["runs"] = true.into();
        }
        json!({
            "name": self.name,
            "box": toolbox,
            "description": self.description,
            "parameters": {
                "type": "object",
                "properties": (self.arguments)(),
                "required": self.required,
            },
            "uses": uses,
            "seconds": self.seconds,
        })
    }
}

impl Answer {
    pub fn to_json(&self) -> Value {
        let mut answer = json!({ "text": self.text });
        if !self.notes.is_empty() {
            answer["notes"] = self.notes.clone().into();
        }
        answer
    }
}
