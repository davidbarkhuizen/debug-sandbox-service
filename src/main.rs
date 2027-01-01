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
        // Hidden, as only the service starts it, in a sandbox.
        [one] if one == "starter" => return sandbox::starter::main(),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
