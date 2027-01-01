use std::process::ExitCode;

use debug_sandbox_service::log::log;
use debug_sandbox_service::{VERSION, sandbox, service};

const USAGE: &str = "\
Usage: debug-sandbox-service serve [--port NUMBER] | --help | --version

serve runs until SIGTERM, at port 7391 of 127.0.0.1 if no other is given. It has
to be started by systemd, with a control group of its own. See docs/units.md.";

fn main() -> ExitCode {
    // Not `args`, which panics if an argument is not UTF-8.
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    match arguments.as_slice() {
        [one] if one == "--version" => println!("debug-sandbox-service {VERSION}"),
        [one] if one == "--help" => println!("{USAGE}"),
        [one] if one == "serve" => return serve(None),
        [one, two, port] if one == "serve" && two == "--port" => {
            let Some(port) = port.to_str().and_then(|port| port.parse().ok()) else {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            };
            return serve(Some(port));
        }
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

fn serve(port: Option<u16>) -> ExitCode {
    match service::serve(port) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log(format_args!("debug-sandbox-service: {error}"));
            ExitCode::FAILURE
        }
    }
}
