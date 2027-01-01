//! The box `python`: `docs/python.md`.

use std::ffi::OsString;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::arguments::{Argument, Kind};
use super::check::CHECK_PYTHON_CODE;
use super::pytest::RUN_PYTEST;
use super::result::{add_output, ended, no_outcome, no_sandbox, notes};
use super::stack;
use super::table::{Answer, Tool, Toolbox, Work};
use crate::errors::Error;
use crate::files::{self, FILES, Folder, ROOM, is_name, is_path};
use crate::sandbox::groups::Limits;
use crate::sandbox::{self, Ended, LARGEST, Order, Outcome, Reason};

/// The most characters of a source in an argument.
const SOURCE: usize = 64_000;

/// How many files are listed.
const LISTED: usize = 100;

/// How many deleted files are named.
const DELETED: usize = 5;

pub const PYTHON: Toolbox = Toolbox {
    name: "python",
    purpose: "Check, run and test Python programs in a sandbox",
    tools: &[
        PUT_PYTHON_FILES,
        WRITE_PYTHON_FILE,
        CHECK_PYTHON_CODE,
        RUN_PYTHON,
        RUN_PYTEST,
        LIST_PYTHON_PACKAGES,
    ],
};

const PUT_PYTHON_FILES: Tool = Tool {
    name: "put_python_files",
    description: "Copies files of the workspace into the Python program. Folders are not kept, so \
        make one call for each folder: for shop/cart.py and tests/test_cart.py, one with \
        folder: shop, and one with folder: tests. start_empty deletes everything, also what \
        earlier calls brought, so it belongs only in the first call. Put sources, and data that \
        the program reads, also if it is no text. Programs see these copies, and not the \
        workspace: after a file was edited, put it again. The files of one call can have about \
        17 MB together. Nothing is run.",
    arguments: &[
        Argument {
            name: "files",
            description: "Paths of files in the workspace, and not of folders. All go into the \
                one folder of this call, by the last part of their path",
            kind: Kind::Files,
            required: true,
        },
        Argument {
            name: "folder",
            description: "The one folder for all files of this call, as imports name it: shop \
                for src/shop/cart.py, if it is imported as shop.cart. Leave it out only for \
                files of the top folder",
            kind: Kind::Text(PATH),
            required: false,
        },
        Argument {
            name: "start_empty",
            description: "True first deletes all files of the program, in all folders, as after \
                renaming a module. Only for the first of several calls",
            kind: Kind::Flag,
            required: false,
        },
    ],
    runs: false,
    job: false,
    needs: &[],
    seconds: 20,
    call: put_python_files,
};

const WRITE_PYTHON_FILE: Tool = Tool {
    name: "write_python_file",
    description: "Writes a file of the Python program that is not in the workspace, such as a \
        small trial or its input. The workspace is not changed. A file that is there already is \
        replaced. Nothing is run.",
    arguments: &[
        Argument {
            name: "path",
            description: "Where it goes in the program, such as try.py or shop/cart.py. Folders \
                are made",
            kind: Kind::Text(PATH),
            required: true,
        },
        Argument {
            name: "source_code",
            description: "All of the file. If it should be empty, as __init__.py often is, write \
                a line with a comment",
            kind: Kind::Text(SOURCE),
            required: true,
        },
    ],
    runs: false,
    job: false,
    needs: &[],
    seconds: 20,
    call: write_python_file,
};

const RUN_PYTHON: Tool = Tool {
    name: "run_python",
    description: "Runs the Python program in a sandbox until it ends, and returns its output. It \
        sees what put_python_files and write_python_file brought, and not the workspace: put \
        files again after an edit. An exception that nobody caught is in stderr. After a \
        timeout, stopped_at says where each thread was. There is no internet and no way to \
        install packages. All processes together have 512 MB and 64 processes or threads. A \
        file or a piece of shared memory can have 16 MB: beyond that, writing fails with File \
        too large. What the program writes is gone afterwards, also in its own folder, so print \
        what you want to see. files_left names it.",
    arguments: &[
        Argument {
            name: "script_path",
            description: "The file to run, such as main.py. Python looks for imports in the \
                folder of this file. Either this or module",
            kind: Kind::Text(PATH),
            required: false,
        },
        Argument {
            name: "module",
            description: "The module to run, as by python -m, such as shop.main. Python looks \
                for imports in the top folder, so this is the way for a file in a package",
            kind: Kind::Text(PATH),
            required: false,
        },
        Argument {
            name: "arguments",
            description: "What the program gets in sys.argv, exactly as it is here",
            kind: Kind::Texts,
            required: false,
        },
        Argument {
            name: "environment_vars",
            description: "Variables of the environment for the program",
            kind: Kind::Pairs,
            required: false,
        },
        Argument {
            name: "stdin",
            description: "What the program can read from its standard input. Empty if it is not \
                given",
            kind: Kind::Text(INPUT),
            required: false,
        },
        Argument {
            name: "timeout_seconds",
            description: "After this time the program is ended. 30 if it is not given",
            kind: Kind::Number(1, 120),
            required: false,
        },
    ],
    runs: true,
    job: true,
    needs: &["python3"],
    seconds: 130,
    call: run_python,
};

const LIST_PYTHON_PACKAGES: Tool = Tool {
    name: "list_python_packages",
    description: "Says which version of Python runs the program, and which packages can be \
        imported besides the standard library, with their versions. No others can be installed. \
        These are the names by which packages are installed. The name to import can differ: \
        PyYAML is imported as yaml.",
    arguments: &[],
    runs: false,
    job: true,
    needs: &["python3"],
    seconds: 20,
    call: list_python_packages,
};

/// Ten parts of 100, and what is between them.
const PATH: usize = 1_009;

/// The most characters of the standard input.
const INPUT: usize = 16_000;

/// How many packages are listed, and how many files in a message.
const PACKAGES: usize = 300;
const NAMED: usize = 20;

const PYTHON3: &str = "/usr/bin/python3";

/// For all programs. A call can set others.
const ENVIRONMENT: [(&str, &str); 3] = [
    // What was printed has arrived when the program is ended.
    ("PYTHONUNBUFFERED", "1"),
    // As many as the program may use. A pool would otherwise start one process
    // for each processor of the machine.
    ("PYTHON_CPU_COUNT", "2"),
    // Nobody attaches to it from outside.
    ("PYTHON_DISABLE_REMOTE_DEBUG", "1"),
];

/// Reads the lists of what is installed, and imports none of it.
const PACKAGES_SCRIPT: &str = "\
import importlib.metadata, json, platform
packages = {}
for one in importlib.metadata.distributions():
    name, version = one.name, one.version
    if isinstance(name, str) and isinstance(version, str):
        packages.setdefault(name, version)
print(json.dumps({'python': platform.python_version(), 'packages': packages}))
";

fn put_python_files(work: &mut Work) -> Result<Answer, Error> {
    let folder = work.arguments.text("folder").unwrap_or_default();
    if !folder.is_empty() && !is_path(folder) {
        return Err(wrong_path("folder"));
    }
    let files = work.arguments.files("files")?;
    let mut all = Vec::with_capacity(files.len());
    for (file, number) in files.iter().zip(1..) {
        // The client should send a name only. One with a folder in it is a mistake.
        if !is_name(&file.name) {
            return Err(wrong_path(&format!("the name of file {number}")));
        }
        let path = match folder {
            "" => file.name.clone(),
            folder => format!("{folder}/{}", file.name),
        };
        all.push((path, &*file.content));
    }
    let all: Vec<_> = all.iter().map(|(path, file)| (&**path, *file)).collect();
    let mut answer = put(work, &all, work.arguments.flag("start_empty"))?;
    // It makes a folder a package, and the top folder is none.
    if all.iter().any(|(path, _)| *path == "__init__.py") {
        answer.notes.push(
            "__init__.py is part of a package, but all files of this call lie in the top folder \
             now, without the folders that they have in the workspace. Put the files of each \
             package by a call of their own, with folder. start_empty in the first of them \
             deletes these"
                .into(),
        );
    }
    Ok(answer)
}

fn write_python_file(work: &mut Work) -> Result<Answer, Error> {
    let path = work.arguments.text("path").unwrap_or_default();
    if !is_path(path) {
        return Err(wrong_path("path"));
    }
    let source = work.arguments.text("source_code").unwrap_or_default();
    put(work, &[(path, source.as_bytes())], false)
}

fn put(work: &mut Work, files: &[(&str, &[u8])], start_empty: bool) -> Result<Answer, Error> {
    let folder = &mut *work.folder;
    let before: Vec<_> = folder.names().map(str::to_owned).collect();
    folder
        .put(files, start_empty)
        .map_err(|error| match error {
            files::Error::Name => wrong_path("a path"),
            files::Error::TooLarge => Error::new(
                413,
                "too_large",
                format!("a file can have at most {LARGEST} bytes"),
            ),
            files::Error::Full => {
                let message = format!(
                    "the program can have at most {FILES} files with {ROOM} bytes together. \
                 put_python_files with start_empty deletes the old ones"
                );
                Error::new(413, "too_large", message)
            }
            files::Error::Conflict(path) => Error::invalid(format!(
                "{path} cannot be both a file and a folder. put_python_files with start_empty \
             deletes the old files"
            )),
            files::Error::Failed(_) => {
                Error::new(500, "internal", "the files could not be written")
            }
        })?;
    *work.put = Some(0);
    let put: Vec<_> = files.iter().map(|(path, _)| path).collect();
    let all: Vec<_> = folder.names().take(LISTED).collect();
    let count = folder.names().count();
    let mut notes = Vec::new();
    if count > LISTED {
        notes.push(format!("all_files has only the first {LISTED}"));
    }
    // One that was put again is not gone.
    let is_gone = |name: &&String| !folder.names().any(|now| now == *name);
    let gone: Vec<_> = before.iter().filter(is_gone).map(String::as_str).collect();
    if !gone.is_empty() {
        let more = if gone.len() > DELETED {
            ", and more"
        } else {
            ""
        };
        notes.push(format!(
            "start_empty deleted files that were there, {} in all: {}{more}. Put again what the \
             program still needs. A further call for another folder must not have start_empty",
            gone.len(),
            gone[..gone.len().min(DELETED)].join(", ")
        ));
    }
    let text = json!({ "put": put, "all_files": all, "file_count": count });
    Ok(Answer {
        text: text.to_string(),
        notes,
    })
}

fn run_python(work: &mut Work) -> Result<Answer, Error> {
    let given = work.arguments;
    let mut line = vec!["-B", "-X", "faulthandler"];
    match (given.text("script_path"), given.text("module")) {
        (Some(path), None) => {
            if !is_path(path) {
                return Err(wrong_path("script_path"));
            }
            if !work.folder.names().any(|name| name == path) {
                return Err(no_such_file(path, work.folder));
            }
            line.push(path);
        }
        (None, Some(module)) => {
            if !is_module(module) {
                let message = "module has to be a name as in import, such as shop.main";
                return Err(Error::invalid(message));
            }
            line.extend(["-m", module]);
        }
        _ => return Err(Error::invalid("give script_path or module, and not both")),
    }
    line.extend(given.texts("arguments"));
    let mut environment = environment();
    let more = given.pairs("environment_vars").into_iter();
    environment.extend(more.map(|(name, value)| (name.into(), value.into())));
    let time = Duration::from_secs(given.number("timeout_seconds").unwrap_or(30));
    let input = given.text("stdin").unwrap_or_default();
    let order = Order {
        environment,
        kind: sandbox::Kind::Tree,
        ..order(work.folder, &line)
    };
    let outcome = run(work, order, input.as_bytes(), time)?;
    let why = String::from_utf8_lossy(&outcome.errors).into_owned();
    let (mut fields, mut notes, outcome) = ran(work, outcome, &[]);
    let places = "A script finds what is in its own folder, and module what is in the top folder";
    notes.extend(explanation(&why, work.folder, places));
    let text = add_output(&mut fields, &mut notes, &outcome.output, &outcome.errors);
    Ok(Answer { text, notes })
}

/// For all programs of the client.
pub(super) fn environment() -> Vec<(OsString, OsString)> {
    let all = ENVIRONMENT.into_iter();
    all.map(|(name, value)| (name.into(), value.into()))
        .collect()
}

/// What there is to say of each program of the client, but for its output. The
/// stack after a timeout is taken out of that, and has no frames under the paths
/// in `hidden`.
pub(super) fn ran(
    work: &Work,
    mut outcome: Outcome,
    hidden: &[&str],
) -> (Map<String, Value>, Vec<String>, Outcome) {
    let mut fields = ended(&outcome);
    let mut notes = notes(&outcome);
    if outcome.ended == Ended::Timeout {
        let stack = stack::take(&outcome.errors, hidden);
        let frames = stack.map(|(frames, rest)| {
            outcome.errors = rest;
            frames
        });
        fields.insert("stopped_at".into(), frames.unwrap_or_default().into());
    }
    let (left, count) = &outcome.left;
    if *count > left.len() as u64 {
        notes.push(format!("files_left has {} of {count} files", left.len()));
    }
    let left = left
        .iter()
        .map(|file| json!({ "path": file.path, "size": file.size }));
    fields.insert("files_left".into(), left.collect());
    let put = match *work.put {
        None => "never".to_owned(),
        Some(1) => "1 call ago".to_owned(),
        Some(calls) => format!("{calls} calls ago"),
    };
    fields.insert("files_put".into(), put.into());
    (fields, notes, outcome)
}

/// Explains an error that comes from the sandbox, or that is frequent. `places`
/// says where modules are looked for.
pub(super) fn explanation(errors: &str, folder: &Folder, places: &str) -> Option<String> {
    // Helpers of Python can write more after the reason.
    let last = |begin: &str| errors.lines().rev().find(|line| line.starts_with(begin));
    if last("OSError: [Errno 27] File too large").is_some() {
        return Some("a file or a piece of shared memory can have at most 16 MB here".into());
    }
    let begin = "ModuleNotFoundError: No module named '";
    let name = last(begin)?
        .strip_prefix(begin)?
        .split(['\'', '.'])
        .next()?;
    // The program wrote it, so nothing else than a name is repeated.
    if !is_module(name) || name.len() > 100 {
        return None;
    }
    let is_own = folder.names().any(|path| {
        path.split('/')
            .any(|part| part == name || part.strip_suffix(".py") == Some(name))
    });
    Some(if is_own {
        format!("{name} is in the program, and was not found from there. {places}")
    } else {
        format!(
            "there is no {name} in the program, and no package {name} here. If it is part of the \
             program, its files were not put, or lie in another folder. If not, it cannot be \
             installed: list_python_packages names the packages that there are"
        )
    })
}

fn list_python_packages(work: &mut Work) -> Result<Answer, Error> {
    // By -I, nothing of the program is imported.
    let order = order(work.folder, &["-I", "-B", "-c", PACKAGES_SCRIPT]);
    let outcome = run(work, order, b"", Duration::from_secs(10))?;
    let found = (outcome.ended == Ended::Exit(0))
        .then(|| serde_json::from_slice::<Value>(&outcome.output).ok())
        .flatten();
    let is_short = |value: &Value| value.as_str().is_some_and(|text| text.len() <= 100);
    let found = found.filter(|found| is_short(&found["python"]) && found["packages"].is_object());
    let Some(found) = found else {
        let message = "the packages of Python could not be read on the machine of the service";
        return Err(Error::new(424, "missing", message));
    };
    let all = found["packages"].as_object().into_iter().flatten();
    let all: Vec<_> = all
        .filter(|(name, version)| name.len() <= 100 && is_short(version))
        .collect();
    let count = all.len();
    let first = all.into_iter().take(PACKAGES);
    let first: Map<_, _> = first
        .map(|(name, version)| (name.clone(), version.clone()))
        .collect();
    let mut notes = Vec::new();
    if count > PACKAGES {
        notes.push(format!("these are {PACKAGES} of {count} packages"));
    }
    Ok(Answer {
        text: json!({ "python": found["python"], "packages": first }).to_string(),
        notes,
    })
}

/// To run Python with these arguments.
pub(super) fn order(folder: &Folder, arguments: &[&str]) -> Order {
    Order {
        work: folder.path().to_owned(),
        program: PYTHON3.into(),
        arguments: arguments.iter().map(OsString::from).collect(),
        environment: Vec::new(),
        limits: Limits::ONE,
        kind: sandbox::Kind::Program,
    }
}

pub(super) fn run(
    work: &Work,
    order: Order,
    input: &[u8],
    time: Duration,
) -> Result<Outcome, Error> {
    let spawner = work.spawner.ok_or_else(no_sandbox)?;
    let sandbox = spawner.start(order).map_err(|error| no_outcome(&error))?;
    let outcome = sandbox
        .run_unless(Some(work.stop), input, time)
        .map_err(|error| no_outcome(&error))?;
    if outcome.ended == Ended::NotStarted(Reason::NotFound) {
        let message = "python3 is not on the machine of the service";
        return Err(Error::new(424, "missing", message));
    }
    Ok(outcome)
}

/// A name as in `import`: no option, no path.
fn is_module(name: &str) -> bool {
    name.split('.').all(|part| {
        part.bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            && part
                .bytes()
                .next()
                .is_some_and(|byte| !byte.is_ascii_digit())
    })
}

pub(super) fn no_such_file(path: &str, folder: &Folder) -> Error {
    let names: Vec<_> = folder.names().take(NAMED).collect();
    let more = if folder.names().count() > NAMED {
        ", and more"
    } else {
        ""
    };
    let put = match &*names.join(", ") {
        "" => "No file was put yet: use put_python_files".to_owned(),
        names => format!("Put so far: {names}{more}"),
    };
    Error::new(422, "no_such_file", format!("there is no {path}. {put}"))
}

pub(super) fn wrong_path(what: &str) -> Error {
    Error::invalid(format!(
        "{what} is not possible. Paths have at most 10 parts with / between them, each of 1 to \
         100 letters a to z, digits, dots, _ and -, beginning with a letter, a digit or _"
    ))
}
