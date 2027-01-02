//! Check or export a snapshot.

use crate::cli::call::{Call, Reply};
use crate::cli::command::{Command, Opt};
use crate::cli::output::Output;
use crate::cli::show;
use crate::engine::Access;
use crate::engine::check::check;
use crate::engine::zip::write_zip;
use crate::fs::Mode;
use crate::path::shown;
use anyhow::Result;
use serde_json::{Value, json};

pub static COMMANDS: &[Command] = &[
    Command::new(
        "utility validate",
        "<id>",
        "Check that a snapshot is complete and undamaged",
        run_validate,
    ),
    Command::new(
        "utility export",
        "<id>",
        "Write a whole snapshot to one file",
        run_export,
    )
    .options(&[
        Opt::value("format", "format", "json or zip").short("f"),
        Opt::value(
            "output",
            "path",
            "Where in the workspace (default: .snapshots/exports)",
        )
        .short("o"),
    ]),
];

fn run_validate(call: &Call) -> Result<Reply> {
    let store = call.open(Access::Read)?;
    let (mut missing, mut corrupted, mut errors) = (Vec::new(), Vec::new(), Vec::new());
    let found = store.find_snapshot(call.arg(0));
    let exists = found.is_ok();
    match found {
        Err(err) => errors.push(format!("{err:#}")),
        Ok(snapshot) => {
            for file in check(&store, [snapshot]) {
                errors.push(file.to_string());
                if !file.path.is_empty() {
                    let list = if file.missing {
                        &mut missing
                    } else {
                        &mut corrupted
                    };
                    list.push(file.path);
                }
            }
        }
    }
    let is_valid = errors.is_empty();
    let validation = json!({
        "isValid": is_valid,
        "exists": exists,
        "hasIntegrityIssues": exists && !is_valid,
        "missingFiles": missing,
        "corruptedFiles": corrupted,
        "errors": errors,
    });
    let message = if is_valid {
        "Snapshot is valid"
    } else {
        "Snapshot has issues"
    };
    Ok(Reply::new()
        .with("validation", validation)
        .with("message", message))
}

fn run_export(call: &Call) -> Result<Reply> {
    let format = call.format(["json", "zip"])?;
    let config = call.config()?;
    let store = call.open(Access::Read)?;
    let snapshot = store.find_snapshot(call.arg(0))?;
    let default = format!("{}/exports/{}.{format}", config.location, snapshot.id);
    let output = Output::new(call, config, call.text("output").unwrap_or(&default))?;
    let size = if format == "zip" {
        write_zip(&store, snapshot, &output.path)?
    } else {
        let whole = Value::Object(show::whole_snapshot(&store, snapshot)?);
        let text = format!("{whole}\n");
        output.write(text.as_bytes(), Mode::File)?;
        text.len() as u64
    };
    let path = shown(&output.path);
    let export = json!({ "success": true, "exportPath": path, "format": format, "size": size });
    Ok(Reply::new()
        .with("export", export)
        .with("message", format!("Snapshot exported to {path}")))
}
