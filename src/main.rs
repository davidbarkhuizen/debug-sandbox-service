use std::path::Path;
use std::process::ExitCode;

use debug_sandbox_service::log::{log, only_places_of_panics};
use debug_sandbox_service::remote::access;
use debug_sandbox_service::{VERSION, sandbox, service};

const USAGE: &str = "\
Usage: debug-sandbox-service serve [--port NUMBER] | access [--file FILE]
       | --help | --version

serve runs until SIGTERM, at port 7391 of 127.0.0.1 if no other is given. It has
to be started by systemd, with a control group of its own. See docs/units.md.

access is what the SSH server runs for clients on another machine. It prints how
they reach the service, with the secret, and prints it again after each change,
until the connection ends. See docs/spec.md.";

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
        [one] if one == "access" => return access(Path::new(access::FILE)),
        // By the configuration of the SSH server. A client cannot give this.
        [one, two, file] if one == "access" && two == "--file" => {
            return access(Path::new(file));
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

fn access(file: &Path) -> ExitCode {
    only_places_of_panics();
    match access::run(file, std::io::stdout(), access::EVERY) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log(format_args!("debug-sandbox-service: {error}"));
            ExitCode::FAILURE
        }
    }
}
