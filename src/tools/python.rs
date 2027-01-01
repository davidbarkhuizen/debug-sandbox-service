//! The box `python`: `docs/python.md`.

use serde_json::json;

use super::arguments::{Argument, Kind};
use super::table::{Answer, Tool, Toolbox, Work};
use crate::errors::Error;
use crate::files::{self, FILES, Folder, ROOM, is_name, is_path};
use crate::sandbox::LARGEST;

/// The most characters of a source in an argument.
const SOURCE: usize = 64_000;

/// How many files are listed.
const LISTED: usize = 100;

pub const PYTHON: Toolbox = Toolbox {
    name: "python",
    purpose: "Run Python programs in a sandbox",
    tools: &[PUT_PYTHON_FILES, WRITE_PYTHON_FILE],
};

const PUT_PYTHON_FILES: Tool = Tool {
    name: "put_python_files",
    description: "Copies files of the workspace into a folder of the Python program: sources, and \
        data that it reads, also if it is no text. A file that is there already is replaced. \
        Programs see these copies, and not the workspace. So after a file was edited, put it \
        again. Folders are not kept: for src/shop/cart.py, which is imported as shop.cart, say \
        folder: shop. One call is for one folder. The files of one call can have about 17 MB \
        together. Nothing is run.",
    arguments: &[
        Argument {
            name: "files",
            description: "Paths of files in the workspace, and not of folders. All go into the \
                same folder of the program, by the last part of their path",
            kind: Kind::Files,
            required: true,
        },
        Argument {
            name: "folder",
            description: "The folder of the program for these files, such as shop or shop/pages. \
                It is made if it is not there. Leave it out for the top, where programs start",
            kind: Kind::Text(PATH),
            required: false,
        },
        Argument {
            name: "start_empty",
            description: "True first deletes all files of the program, as after renaming a module",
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

/// Ten parts of 100, and what is between them.
const PATH: usize = 1_009;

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
    put(work.folder, &all, work.arguments.flag("start_empty"))
}

fn write_python_file(work: &mut Work) -> Result<Answer, Error> {
    let path = work.arguments.text("path").unwrap_or_default();
    if !is_path(path) {
        return Err(wrong_path("path"));
    }
    let source = work.arguments.text("source_code").unwrap_or_default();
    put(work.folder, &[(path, source.as_bytes())], false)
}

fn put(folder: &mut Folder, files: &[(&str, &[u8])], start_empty: bool) -> Result<Answer, Error> {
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
    let put: Vec<_> = files.iter().map(|(path, _)| path).collect();
    let all: Vec<_> = folder.names().take(LISTED).collect();
    let count = folder.names().count();
    let mut notes = Vec::new();
    if count > LISTED {
        notes.push(format!("all_files has only the first {LISTED}"));
    }
    let text = json!({ "put": put, "all_files": all, "file_count": count });
    Ok(Answer {
        text: text.to_string(),
        notes,
    })
}

fn wrong_path(what: &str) -> Error {
    Error::invalid(format!(
        "{what} is not possible. Paths have at most 10 parts with / between them, each of 1 to \
         100 letters a to z, digits, dots, _ and -, beginning with a letter, a digit or _"
    ))
}
