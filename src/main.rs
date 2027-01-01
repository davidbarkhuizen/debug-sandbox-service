use std::process::ExitCode;

use debug_sandbox_service::{VERSION, sandbox};

const USAGE: &str = "\
Usage: debug-sandbox-service [--help | --version]

Nothing is built yet but this. See docs/spec.md.";

fn main() -> ExitCode {
    // Not `args`, which panics if an argument is not UTF-8.
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    match arguments.as_slice() {
        [one] if one == "--version" => println!("debug-sandbox-service {VERSION}"),
        [one] if one == "--help" => println!("{USAGE}"),
        // Hidden, as only the service starts these two, on the way into a
        // sandbox and in it.
        [one] if one == "starter" => return sandbox::starter::main(),
        [one, rest @ ..] if one == "enter" => return sandbox::starter::enter(rest),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
