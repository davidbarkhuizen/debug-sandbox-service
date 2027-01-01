//! What a tool takes. Clients are told of it, and what they send is checked, by
//! the same description. So no tool has to trust its arguments.

use std::collections::BTreeSet;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde_json::{Map, Value, json};

use crate::errors::Error;

/// The most texts in a list, and pairs of names and values.
pub const TEXTS: usize = 32;

/// The most characters of each of them.
pub const TEXT: usize = 1_000;

/// The most files in a list.
pub const FILES: usize = 100;

#[derive(Debug)]
pub struct Argument {
    pub name: &'static str,
    /// For the model. The limits are added to it.
    pub description: &'static str,
    pub kind: Kind,
    pub required: bool,
}

#[derive(Debug)]
pub enum Kind {
    /// With at most so many characters.
    Text(usize),
    /// A list, for the command line of a program. So there is no zero byte.
    Texts,
    /// Names with values, for the environment of a program.
    Pairs,
    /// A whole number, from the first to the last.
    Number(u64, u64),
    Flag,
    /// Files of the client's workspace, at least one. The model gives their
    /// paths, and the client sends their content.
    Files,
}

/// A file as a client sends it.
#[derive(Debug, PartialEq, Eq)]
pub struct File {
    /// The path in the client's workspace. Nothing is known of it: it is the
    /// client's. A tool that writes the file has to check it.
    pub path: String,
    pub content: Vec<u8>,
}

/// The arguments of a call. They fit to what the tool takes.
#[derive(Clone, Copy, Debug)]
pub struct Arguments<'a> {
    known: &'a [Argument],
    given: &'a Map<String, Value>,
}

impl Argument {
    /// As JSON Schema.
    pub fn to_json(&self) -> Value {
        let (mut schema, limits) = match self.kind {
            Kind::Text(most) => (
                json!({ "type": "string" }),
                format!("At most {most} characters"),
            ),
            Kind::Texts => (
                json!({ "type": "array", "items": { "type": "string" } }),
                format!("At most {TEXTS}, each of at most {TEXT} characters"),
            ),
            Kind::Pairs => (
                json!({ "type": "object", "additionalProperties": { "type": "string" } }),
                format!("At most {TEXTS}, each name and value of at most {TEXT} characters"),
            ),
            Kind::Number(least, most) => (
                json!({ "type": "integer", "minimum": least, "maximum": most }),
                format!("From {least} to {most}"),
            ),
            Kind::Flag => (json!({ "type": "boolean" }), String::new()),
            Kind::Files => (
                json!({ "type": "array", "items": { "type": "string" } }),
                format!("1 to {FILES}"),
            ),
        };
        let description = match &*limits {
            "" => self.description.to_owned(),
            limits => format!("{}. {limits}", self.description),
        };
        schema["description"] = description.into();
        schema
    }

    /// Says what is wrong, without what was given: that is the client's.
    fn check(&self, value: &Value) -> Result<(), String> {
        let is_short = |text: &str| text.chars().count() <= TEXT && !text.contains('\0');
        match self.kind {
            Kind::Text(most) => match value.as_str() {
                None => Err("has to be text".into()),
                Some(text) if text.chars().count() > most => {
                    Err(format!("can have at most {most} characters"))
                }
                Some(_) => Ok(()),
            },
            Kind::Texts => {
                let list = value.as_array().filter(|list| list.len() <= TEXTS);
                let good = list.is_some_and(|list| {
                    list.iter().all(|text| text.as_str().is_some_and(is_short))
                });
                good.then_some(()).ok_or_else(|| {
                    format!(
                        "has to be a list of at most {TEXTS} texts, each of at most {TEXT} \
                         characters and without a zero byte"
                    )
                })
            }
            Kind::Pairs => {
                let pairs = value.as_object().filter(|pairs| pairs.len() <= TEXTS);
                let good = pairs.is_some_and(|pairs| {
                    pairs.iter().all(|(name, value)| {
                        !name.is_empty()
                            && !name.contains('=')
                            && is_short(name)
                            && value.as_str().is_some_and(is_short)
                    })
                });
                good.then_some(()).ok_or_else(|| {
                    format!(
                        "has to have at most {TEXTS} names with texts, each of at most {TEXT} \
                         characters and without a zero byte, and no = in a name"
                    )
                })
            }
            Kind::Number(least, most) => {
                let number = value.as_u64();
                let good = number.is_some_and(|number| (least..=most).contains(&number));
                good.then_some(())
                    .ok_or_else(|| format!("has to be a whole number from {least} to {most}"))
            }
            Kind::Flag => {
                let good = value.is_boolean();
                good.then_some(())
                    .ok_or_else(|| "has to be true or false".into())
            }
            Kind::Files => {
                let list = value
                    .as_array()
                    .filter(|list| (1..=FILES).contains(&list.len()));
                let good = list.is_some_and(|list| list.iter().all(is_file));
                good.then_some(())
                    .ok_or_else(|| format!("has to be a list of 1 to {FILES} files"))
            }
        }
    }
}

fn is_file(value: &Value) -> bool {
    value.as_object().is_some_and(|file| {
        file.len() == 2
            && ["path", "base64"]
                .iter()
                .all(|field| file.get(*field).is_some_and(Value::is_string))
    })
}

impl<'a> Arguments<'a> {
    pub fn new(
        known: &'a [Argument],
        given: &'a Map<String, Value>,
    ) -> Result<Arguments<'a>, Error> {
        if !given
            .keys()
            .all(|name| known.iter().any(|one| one.name == name))
        {
            let names: Vec<_> = known.iter().map(|argument| argument.name).collect();
            let all = match names.join(", ") {
                all if all.is_empty() => "This tool has none".to_owned(),
                all => format!("There are: {all}"),
            };
            return Err(Error::invalid(format!("there is no such argument. {all}")));
        }
        for argument in known {
            let name = argument.name;
            match given.get(name) {
                Some(value) => argument
                    .check(value)
                    .map_err(|wrong| Error::invalid(format!("{name} {wrong}")))?,
                None if argument.required => {
                    return Err(Error::invalid(format!("{name} is missing")));
                }
                None => {}
            }
        }
        Ok(Arguments { known, given })
    }

    /// `None` if it was not given.
    fn get(&self, name: &str) -> Option<&'a Value> {
        debug_assert!(self.known.iter().any(|one| one.name == name), "{name}");
        self.given.get(name)
    }

    pub fn text(&self, name: &str) -> Option<&'a str> {
        self.get(name)?.as_str()
    }

    pub fn number(&self, name: &str) -> Option<u64> {
        self.get(name)?.as_u64()
    }

    /// One that was not given is not set.
    pub fn flag(&self, name: &str) -> bool {
        self.get(name).and_then(Value::as_bool).unwrap_or(false)
    }

    pub fn texts(&self, name: &str) -> Vec<&'a str> {
        let list = self.get(name).and_then(Value::as_array);
        let list = list.into_iter().flatten();
        list.filter_map(Value::as_str).collect()
    }

    pub fn pairs(&self, name: &str) -> Vec<(&'a str, &'a str)> {
        let pairs = self.get(name).and_then(Value::as_object);
        let pairs = pairs.into_iter().flatten();
        pairs
            .filter_map(|(name, value)| Some((&**name, value.as_str()?)))
            .collect()
    }

    /// No two have the same path.
    pub fn files(&self, name: &str) -> Result<Vec<File>, Error> {
        let list = self.get(name).and_then(Value::as_array);
        let list = list.into_iter().flatten();
        let files = list.map(|file| {
            let content = BASE64_STANDARD
                .decode(file["base64"].as_str().unwrap_or_default())
                .map_err(|_| Error::invalid(format!("{name} has a file that is no base64")))?;
            Ok(File {
                path: file["path"].as_str().unwrap_or_default().to_owned(),
                content,
            })
        });
        let files = files.collect::<Result<Vec<_>, Error>>()?;
        let paths: BTreeSet<_> = files.iter().map(|file| &file.path).collect();
        if paths.len() < files.len() {
            return Err(Error::invalid(format!("two of {name} have the same path")));
        }
        Ok(files)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn argument(name: &'static str, kind: Kind) -> Argument {
        Argument {
            name,
            description: "For a test",
            kind,
            required: false,
        }
    }

    const KNOWN: &[Argument] = &[
        argument("text", Kind::Text(5)),
        argument("list", Kind::Texts),
        argument("pairs", Kind::Pairs),
        argument("number", Kind::Number(1, 120)),
        argument("flag", Kind::Flag),
        argument("files", Kind::Files),
    ];

    fn check(known: &[Argument], given: &Value) -> Result<(), String> {
        let given = given.as_object().expect("an object");
        let result = Arguments::new(known, given);
        result.map(|_| ()).map_err(|error| {
            assert_eq!((error.status, error.code), (400, "invalid_request"));
            error.message
        })
    }

    #[test]
    fn what_fits_is_taken() {
        let given = json!({
            "text": "ä\n\0xy", "list": ["a", "-b", ""], "pairs": { "A": "b=c", "é": "" },
            "number": 120, "flag": true, "files": [{ "path": "shop/a.py", "base64": "AP8=" }],
        });
        assert_eq!(check(KNOWN, &given), Ok(()));
        let all = Arguments::new(KNOWN, given.as_object().expect("it")).expect("good");
        assert_eq!(all.text("text"), Some("ä\n\0xy"));
        assert_eq!(all.texts("list"), ["a", "-b", ""]);
        assert_eq!(all.pairs("pairs"), [("A", "b=c"), ("é", "")]);
        assert_eq!((all.number("number"), all.flag("flag")), (Some(120), true));
        let file = File {
            path: "shop/a.py".into(),
            content: vec![0, 255],
        };
        assert_eq!(all.files("files"), Ok(vec![file]));

        let none = Map::new();
        let none = Arguments::new(KNOWN, &none).expect("none is needed");
        assert_eq!((none.text("text"), none.number("number")), (None, None));
        assert!(none.texts("list").is_empty() && none.pairs("pairs").is_empty());
        assert!(!none.flag("flag"));
        assert_eq!(
            check(KNOWN, &json!({ "number": 1, "list": [], "pairs": {} })),
            Ok(())
        );
    }

    #[test]
    fn what_does_not_fit_is_refused() {
        let long = "x".repeat(TEXT + 1);
        let file = json!({ "path": "a", "base64": "" });
        let many: Map<_, _> = (0..=TEXTS).map(|n| (n.to_string(), "".into())).collect();
        for (name, value) in [
            ("text", json!("123456")),
            ("text", json!(1)),
            ("text", json!(null)),
            ("list", json!("a")),
            ("list", json!([1])),
            ("list", json!(["a\0"])),
            ("list", json!([long])),
            ("list", json!(vec!["a"; TEXTS + 1])),
            ("pairs", json!(["a"])),
            ("pairs", json!({ "a": 1 })),
            ("pairs", json!({ "": "a" })),
            ("pairs", json!({ "a=b": "a" })),
            ("pairs", json!({ "a\0": "a" })),
            ("pairs", json!({ "a": "a\0" })),
            ("pairs", json!({ "a": long })),
            ("pairs", json!({ long.clone(): "a" })),
            ("pairs", many.into()),
            ("number", json!(0)),
            ("number", json!(121)),
            ("number", json!(-1)),
            ("number", json!(1.5)),
            ("number", json!("1")),
            ("flag", json!(1)),
            ("flag", json!("true")),
            ("files", json!([])),
            ("files", json!("a.py")),
            ("files", json!(["a.py"])),
            ("files", json!([{ "path": "a" }])),
            ("files", json!([{ "path": "a", "base64": 1 }])),
            ("files", json!([{ "name": "a", "base64": "" }])),
            ("files", json!([{ "path": "a", "base64": "", "name": "a" }])),
            ("files", json!(vec![file; FILES + 1])),
        ] {
            let wrong = check(KNOWN, &json!({ name: value })).expect_err(name);
            assert!(wrong.starts_with(name), "{value}: {wrong}");
        }
    }

    #[test]
    fn names_are_known_and_needed() {
        let mut needed = argument("path", Kind::Text(5));
        needed.required = true;
        let known = [needed, argument("flag", Kind::Flag)];
        assert_eq!(
            check(&known, &json!({ "flag": true })),
            Err("path is missing".into())
        );
        let wrong = check(&known, &json!({ "path": "a", "private": 1 }));
        // The name is the client's, and is not repeated.
        let message = "there is no such argument. There are: path, flag";
        assert_eq!(wrong, Err(message.into()));
        let wrong = check(&[], &json!({ "a": 1 }));
        assert_eq!(
            wrong,
            Err("there is no such argument. This tool has none".into())
        );
    }

    #[test]
    fn files_have_to_be_whole_and_different() {
        let code = |files: Value| {
            let given = json!({ "files": files });
            let given = given.as_object().expect("an object");
            let all = Arguments::new(KNOWN, given).expect("it fits");
            all.files("files").map_err(|error| error.code)
        };
        for wrong in ["A", "AP8", "AP8=\n", "A-_=", "AP9="] {
            let files = json!([{ "path": "a", "base64": wrong }]);
            assert_eq!(code(files), Err("invalid_request"), "{wrong:?}");
        }
        let file = json!({ "path": "a/b", "base64": "" });
        assert_eq!(code(json!([file, file])), Err("invalid_request"));
        assert!(code(json!([file, { "path": "b", "base64": "" }])).is_ok());
    }
}
