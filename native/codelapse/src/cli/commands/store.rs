//! The folder all snapshots are kept in.

use crate::cli::call::{Call, Reply};
use crate::cli::command::{Command, Opt};
use crate::engine::Access;
use crate::engine::check::check;
use anyhow::{Result, bail};

pub static COMMANDS: &[Command] = &[
    Command::new(
        "store stats",
        "",
        "Show how many snapshots there are and the space they use",
        run_stats,
    ),
    Command::new("store verify", "", "Check every stored byte", run_verify),
    Command::new(
        "store cleanup",
        "",
        "Free space no snapshot uses",
        run_cleanup,
    )
    .options(&[Opt::flag(
        "to-limit",
        "Also delete the oldest snapshots above the limits in the settings",
    )]),
];

fn run_stats(call: &Call) -> Result<Reply> {
    let store = call.open(Access::Read)?;
    let snapshots = store.snapshots();
    let times = || snapshots.iter().map(|snapshot| snapshot.timestamp);
    let mut reply = Reply::new()
        .with("totalSnapshots", snapshots.len())
        .with("storeBytes", store.objects.total_bytes())
        // What the same files would take as plain copies.
        .with(
            "fileBytes",
            snapshots
                .iter()
                .map(|snapshot| snapshot.total_bytes)
                .sum::<i64>(),
        );
    if let (Some(oldest), Some(newest)) = (times().min(), times().max()) {
        reply.set("oldestSnapshot", oldest);
        reply.set("newestSnapshot", newest);
    }
    Ok(reply)
}

fn run_verify(call: &Call) -> Result<Reply> {
    let store = call.open(Access::Read)?;
    let mut problems: Vec<_> = store.damaged().cloned().collect();
    problems.extend(
        check(&store, store.snapshots())
            .iter()
            .map(ToString::to_string),
    );
    if !problems.is_empty() {
        bail!(
            "{} problems found:\n{}",
            problems.len(),
            problems.join("\n")
        );
    }
    let count = store.snapshots().len();
    Ok(Reply::new().with(
        "message",
        format!("All {count} snapshots are complete and undamaged"),
    ))
}

fn run_cleanup(call: &Call) -> Result<Reply> {
    let mut store = call.open(Access::Write)?;
    let before = store.objects.total_bytes();
    if call.has("to-limit") {
        store.delete_above_limits(call.config()?)?;
    }
    store.collect_garbage()?;
    let after = store.objects.total_bytes();
    Ok(Reply::new()
        .with("freedBytes", before as i64 - after as i64)
        .with("storeBytes", after)
        .with_cleaned(&store))
}
