//! What there is to say of each tool. `GET /v1/info` is made from it.

use serde_json::{Map, Value, json};

use super::arguments::{Argument, Arguments, Kind};
use super::python::PYTHON;

use crate::VERSION;
use crate::errors::Error;
use crate::files::Folder;
use crate::sandbox::Spawner;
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
    pub arguments: &'static [Argument],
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
    pub arguments: Arguments<'a>,
    /// The program of the context: the files that its programs see.
    pub folder: &'a mut Folder,
    /// How many calls ago its files were put or written. `None` if never.
    pub put: &'a mut Option<u32>,
    /// Where programs run. `None` if there can be no sandbox.
    pub spawner: Option<&'a Spawner>,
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

/// All that the service has.
pub const TOOLBOXES: &[Toolbox] = &[PYTHON];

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
        let is_files = |argument: &&Argument| matches!(argument.kind, Kind::Files);
        let files = self.arguments.iter().filter(is_files);
        let files: Vec<_> = files.map(|argument| argument.name).collect();
        if !files.is_empty() {
            uses["files"] = files.into();
        }
        let properties = self.arguments.iter();
        let properties: Map<_, _> = properties
            .map(|argument| (argument.name.to_owned(), argument.to_json()))
            .collect();
        let required = self.arguments.iter().filter(|argument| argument.required);
        let required: Vec<_> = required.map(|argument| argument.name).collect();
        json!({
            "name": self.name,
            "box": toolbox,
            "description": self.description,
            "parameters": {
                "type": "object",
                "properties": properties,
                "required": required,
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
