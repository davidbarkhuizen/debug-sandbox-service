//! `check_python_code`. It runs nothing of the program: Python compiles the
//! files and pyflakes reads them, in a sandbox, as they can be hostile too.

use std::time::Duration;

use serde_json::{Value, json};

use super::arguments::{Argument, Kind};
use super::python::{no_such_file, order, run, src, wrong_path};
use super::table::{Answer, Tool, Work};
use crate::errors::Error;
use crate::files::is_path;
use crate::sandbox::{Ended, Limit, Outcome};

/// How many problems are listed.
const LISTED: usize = 100;

/// The most characters of a message.
const LONGEST: usize = 300;

const SCRIPT: &str = include_str!("scripts/check.py");

pub const CHECK_PYTHON_CODE: Tool = Tool {
    name: "check_python_code",
    description: "Looks for mistakes in the files of the Python program, without running or \
        importing anything of it: what Python cannot compile, and by pyflakes names that are not \
        defined, imports that are not used, and the like. It sees what put_python_files and \
        write_python_file brought, and not the workspace. ok is true if all can be compiled. That \
        does not mean that the program is right, so read the warnings too, and run it or its \
        tests. It does not say whether a module that is imported is there.",
    arguments: &[Argument {
        name: "paths",
        description: "Files of the program, such as shop/cart.py. All of its .py files if it is \
            not given",
        kind: Kind::Texts,
        required: false,
    }],
    runs: false,
    job: true,
    needs: &["python3"],
    seconds: 40,
    call: check_python_code,
};

fn check_python_code(work: &mut Work) -> Result<Answer, Error> {
    let mut paths = work.arguments.texts("paths");
    for path in &paths {
        if !is_path(path) {
            return Err(wrong_path("one of paths"));
        }
        if !work.folder.names().any(|name| name == *path) {
            return Err(no_such_file(path, work.folder));
        }
    }
    if paths.is_empty() {
        let all = work.folder.names();
        paths = all.filter(|name| name.ends_with(".py")).collect();
    }
    if paths.is_empty() {
        return Err(no_such_file("file that ends with .py", work.folder));
    }
    // By -I, nothing of the program is imported.
    let order = order(
        work.folder,
        &[
            "-I",
            "-B",
            "-c",
            SCRIPT,
            src(work.folder).unwrap_or_default(),
        ],
    );
    let input = json!(paths).to_string();
    let outcome = run(work, order, input.as_bytes(), Duration::from_secs(30))?;
    read(&outcome, &paths)
}

struct Problem {
    path: String,
    line: Option<u64>,
    is_error: bool,
    message: String,
}

/// Python has compiled hostile text, so what it said is not trusted.
fn read(outcome: &Outcome, paths: &[&str]) -> Result<Answer, Error> {
    let mut lines = outcome
        .output
        .split_inclusive(|byte| *byte == b'\n')
        // Without its end, it is only a part.
        .filter_map(|line| serde_json::from_slice::<Value>(line.strip_suffix(b"\n")?).ok());
    if lines.next() != Some("ready".into()) {
        let message = match outcome.ended {
            Ended::Exit(0) => "pyflakes is not on the machine of the service",
            _ => "Python does not work on the machine of the service",
        };
        return Err(Error::new(424, "missing", message));
    }
    let (mut problems, mut count, mut checked) = (Vec::new(), 0, 0);
    for (path, line) in paths.iter().zip(lines) {
        checked += 1;
        let found = line[1].as_array().into_iter().flatten();
        let found = found.map(|one| Problem {
            path: (*path).to_owned(),
            line: one[0].as_u64(),
            is_error: one[1] == true,
            message: one[2].as_str().unwrap_or_default().to_owned(),
        });
        let before = problems.len();
        problems.extend(found);
        let sent = problems.len() - before;
        count += usize::try_from(line[0].as_u64().unwrap_or(0)).map_or(sent, |all| all.max(sent));
    }
    let mut notes = Vec::new();
    if let Some(path) = paths.get(checked) {
        let why = match outcome.ended {
            Ended::Timeout => "checking this took too long",
            Ended::Limit(Limit::Memory) => "checking this took more than 512 MB of memory",
            _ => "Python did not survive reading this",
        };
        count += 1;
        problems.push(Problem {
            path: (*path).to_owned(),
            line: None,
            is_error: true,
            message: why.to_owned(),
        });
        let rest = paths.len() - checked - 1;
        if rest > 0 {
            notes.push(format!("files after {path} that were not checked: {rest}"));
        }
    }
    // The errors first. Otherwise they stay in order.
    problems.sort_by_key(|problem| !problem.is_error);
    let ok = problems.first().is_none_or(|problem| !problem.is_error);
    if count > problems.len().min(LISTED) {
        let listed = problems.len().min(LISTED);
        notes.push(format!("these are {listed} of {count} problems"));
    }
    let problems: Vec<_> = problems
        .iter()
        .take(LISTED)
        .map(|problem| {
            let message: String = problem.message.chars().take(LONGEST).collect();
            let severity = if problem.is_error { "error" } else { "warning" };
            json!({
                "path": problem.path, "line": problem.line, "severity": severity,
                "message": message,
            })
        })
        .collect();
    Ok(Answer {
        text: json!({ "ok": ok, "problems": problems }).to_string(),
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATHS: [&str; 3] = ["a.py", "b.py", "c.py"];

    fn answer(ended: Ended, output: &str) -> Result<(Value, String), Error> {
        let outcome = Outcome {
            ended,
            reached: Vec::new(),
            output: output.into(),
            errors: Vec::new(),
            file: None,
            told: (Vec::new(), false),
            left: (Vec::new(), 0),
            duration: Duration::ZERO,
        };
        let answer = read(&outcome, &PATHS)?;
        let text = serde_json::from_str(&answer.text).expect("JSON");
        Ok((text, answer.notes.join("\n")))
    }

    #[test]
    fn a_file_that_ends_python_is_an_error() {
        for (ended, word) in [
            (Ended::Signal(11), "did not survive"),
            (Ended::Timeout, "too long"),
            (Ended::Limit(Limit::Memory), "512 MB"),
            (Ended::Exit(0), "did not survive"),
        ] {
            // The second line has no end.
            let output = "\"ready\"\n[1, [[3, false, \"first\"]]]\n[0, []]";
            let (text, notes) = answer(ended, output).expect("an answer");
            assert_eq!(text["ok"], false);
            let problem = &text["problems"][0];
            assert!(problem["path"] == "b.py" && problem["line"].is_null());
            assert!(problem["message"].to_string().contains(word), "{text}");
            assert_eq!(text["problems"][1]["line"], 3);
            assert_eq!(notes, "files after b.py that were not checked: 1");
        }
    }

    #[test]
    fn output_that_no_check_writes_is_cut() {
        let long = format!("[1, \"{}\", \"{}\"]", "x", "y".repeat(5_000));
        let many = vec![&*long; 500].join(",");
        let output = format!("\"ready\"\n[-1, [{many}]]\n[[], 7]\n{{}}\n[1, []]\n");
        let (text, notes) = answer(Ended::Exit(0), &output).expect("an answer");
        let all = text["problems"].as_array().expect("a list");
        assert_eq!(all.len(), LISTED);
        assert_eq!(all[0]["message"].as_str().map(str::len), Some(LONGEST));
        assert_eq!(notes, "these are 100 of 500 problems");
    }

    #[test]
    fn what_is_missing_is_named() {
        for (ended, output, word) in [
            (Ended::Exit(0), "\"no pyflakes\"\n", "pyflakes"),
            (Ended::Exit(1), "", "Python"),
        ] {
            let error = answer(ended, output).expect_err("an error");
            assert_eq!((error.status, error.code), (424, "missing"));
            assert!(error.message.starts_with(word), "{}", error.message);
        }
    }
}
