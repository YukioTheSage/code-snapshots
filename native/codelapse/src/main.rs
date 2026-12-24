//! CodeLapse saves, restores and compares snapshots of a project folder.
//!
//! `engine` does the work and knows nothing about how it is asked for. `cli`
//! holds everything around it: the command line, the same commands as JSON
//! calls, and the connection to a running VS Code. The other modules are used
//! by both.

mod cli;
mod dates;
mod diff;
mod engine;
mod fs;
mod git;
mod json;
mod path;
mod settings;
mod util;

use std::process::ExitCode;

#[global_allocator]
static MEMORY: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    let args = std::env::args_os().skip(1);
    // Every name a snapshot can hold is text, so nothing is lost here.
    let args = args.map(|arg| arg.to_string_lossy().into_owned()).collect();
    match cli::run(args) {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    }
}
