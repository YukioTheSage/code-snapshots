//! CodeLapse saves, restores and compares snapshots of a project folder.
//!
//! `engine` does the work and knows nothing about how it is asked for. `cli`
//! holds everything around it: the command line, the same commands as JSON
//! calls, and the connection to a running VS Code. `link` connects the project with the
//! same one on other computers. The other modules are used
//! by both.

mod aside;
mod at_risk;
mod cli;
mod dates;
mod diff;
mod downloads;
mod engine;
mod fs;
mod git;
mod json;
mod link;
mod packages;
mod path;
mod proved;
mod secrets;
mod settings;
mod setup;
mod util;
mod worktree;

use std::process::ExitCode;

fn main() -> ExitCode {
    fs::allow_many_open_files();
    fs::keep_own_pipes();
    let args = std::env::args_os().skip(1);
    // Every name a snapshot can hold is text, so nothing is lost here.
    let args = args.map(|arg| arg.to_string_lossy().into_owned()).collect();
    match cli::run(args) {
        0 => ExitCode::SUCCESS,
        1 => ExitCode::FAILURE,
        // Windows has codes that an ExitCode does not hold.
        code => std::process::exit(code),
    }
}
