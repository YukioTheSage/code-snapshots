//! The same work as the commands, asked for with JSON: once ("api"), as a list
//! ("batch"), or line by line ("serve"). A table says which command answers a
//! method, and where its arguments and options are in the data.

use super::ask::error_text;
use super::call::{Call, Given, Reply, Session};
use super::command::Command;
use super::commands::filter::run_filter;
use super::commands::find::{run_find, run_prepare, run_save_vectors, run_unread};
use super::commands::find_command;
use super::commands::snapshots::run_preview;
use super::extension::{self, Failure};
use super::show;
use crate::diff::{LineDiff, as_text};
use crate::engine::compare::{Counts, changes, count_changes, file_changes};
use crate::engine::{Access, Snapshot};
use crate::json::{self, Object, get_path};
use crate::path;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::collections::HashSet;

struct Method {
    name: &'static str,
    work: Work,
    /// The one part of the answer to give back, or empty for all of it.
    pick: &'static str,
    fields: &'static [Field],
}

enum Work {
    /// Two words that name a command.
    Named(&'static str),
    /// One that only the API has.
    Own(&'static Command),
    Extension,
    /// The extension if it is there, or else this program.
    ExtensionOr(&'static Command),
}

impl Method {
    const fn new(name: &'static str, command: &'static str) -> Method {
        Method::of(name, Work::Named(command))
    }

    const fn own(name: &'static str, command: &'static Command) -> Method {
        Method::of(name, Work::Own(command))
    }

    const fn of_extension(name: &'static str) -> Method {
        Method::of(name, Work::Extension)
    }

    const fn extension_or(name: &'static str, command: &'static Command) -> Method {
        Method::of(name, Work::ExtensionOr(command))
    }

    const fn of(name: &'static str, work: Work) -> Method {
        Method {
            name,
            work,
            pick: "",
            fields: &[],
        }
    }

    const fn pick(self, pick: &'static str) -> Method {
        Method { pick, ..self }
    }

    const fn fields(self, fields: &'static [Field]) -> Method {
        Method { fields, ..self }
    }

    /// For `api --list`.
    fn describe(&self) -> Value {
        let mut about = Object::new();
        about.insert("name".into(), self.name.into());
        match self.work {
            Work::Named(command) => about.insert("command".into(), command.into()),
            Work::Extension => about.insert("needsExtension".into(), true.into()),
            Work::Own(_) | Work::ExtensionOr(_) => None,
        };
        if !matches!(self.work, Work::Extension) {
            let data: Value = self.fields.iter().map(Field::describe).collect();
            about.insert("data".into(), data);
        }
        about.into()
    }
}

/// Something in the data that a command wants.
struct Field {
    /// Where to look, first match first: "id|options.id".
    from: &'static str,
    to: Target,
}

enum Target {
    Arg {
        index: usize,
        need: Need,
    },
    Option {
        name: &'static str,
        all_when_empty: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Need {
    Nothing,
    Anything,
    Text,
}

const fn arg(index: usize, from: &'static str) -> Field {
    let need = Need::Text;
    Field {
        from,
        to: Target::Arg { index, need },
    }
}

const fn optional_arg(index: usize, from: &'static str) -> Field {
    let need = Need::Nothing;
    Field {
        from,
        to: Target::Arg { index, need },
    }
}

const fn option(name: &'static str, from: &'static str) -> Field {
    let all_when_empty = false;
    Field {
        from,
        to: Target::Option {
            name,
            all_when_empty,
        },
    }
}

impl Field {
    /// The simplest of the names it can have, and if it can be left out.
    fn describe(&self) -> Value {
        let names = self.from.split('|');
        let name = names.min_by_key(|name| name.matches('.').count());
        let required = matches!(self.to, Target::Arg { need, .. } if need != Need::Nothing);
        json!({ "name": name, "required": required })
    }

    const fn may_be_blank(self) -> Field {
        match self.to {
            Target::Arg { index, .. } => Field {
                from: self.from,
                to: Target::Arg {
                    index,
                    need: Need::Anything,
                },
            },
            Target::Option { .. } => self,
        }
    }

    /// An empty list of files means all of them. A restore does not have this,
    /// because it would then overwrite the workspace.
    const fn all_when_empty(self) -> Field {
        match self.to {
            Target::Option { name, .. } => Field {
                from: self.from,
                to: Target::Option {
                    name,
                    all_when_empty: true,
                },
            },
            Target::Arg { .. } => self,
        }
    }

    /// What to call it in an error.
    fn name(&self) -> &'static str {
        let first = self.from.split('|').next().unwrap_or(self.from);
        first.rsplit('.').next().unwrap_or(first)
    }

    fn find<'a>(&self, data: &'a Value) -> Option<&'a Value> {
        if !data.is_object() {
            // A few methods also take the bare id.
            return matches!(self.to, Target::Arg { index: 0, .. }).then_some(data);
        }
        let found = self.from.split('|').filter_map(|path| get_path(data, path));
        found.into_iter().find(|value| !value.is_null())
    }
}

const SNAPSHOT_ID: Field = arg(0, "id|snapshotId");
const RULE_ID: Field = arg(0, "ruleId|id|pattern");

static METHODS: &[Method] = &[
    Method::new("addAutoSnapshotRule", "rules add").fields(&[arg(0, "rule.pattern|pattern"), arg(1, "rule.intervalMinutes|intervalMinutes|rule.interval|interval"), option("description", "rule.description|description"), option("tags", "rule.tags|tags"), option("enabled", "rule.enabled|enabled")]),
    Method::of_extension("analyzeChunk"),
    Method::of_extension("analyzeFile"),
    Method::of_extension("analyzeQuality"),
    Method::new("addProjectCopy", "copy add").fields(&[arg(0, "name"), option("from", "from"), option("path", "path"), option("include", "include"), option("no-packages", "noPackages"), option("no-setup", "noSetup")]),
    Method::new("autoSnapshotBeforeGitOperation", "git auto-commit").fields(&[arg(0, "operation"), option("description", "description"), option("include-untracked", "includeUntracked")]),
    Method::of_extension("batchAnalyze"),
    Method::of_extension("batchSearch"),
    Method::of_extension("chunkSnapshot"),
    Method::new("cleanUpStore", "store cleanup").fields(&[option("to-limit", "toLimit")]),
    Method::new("clearLogs", "diagnostics clear-logs").fields(&[option("older-than", "olderThan"), option("level", "level")]),
    Method::new("compareProjectCopy", "copy compare").fields(&[optional_arg(0, "name"), option("content", "includeContent")]),
    Method::new("compareSnapshotFile", "files compare").fields(&[arg(0, "snapshotId1|id1"), arg(1, "snapshotId2|id2"), arg(2, "filePath"), option("context", "contextLines|options.contextLines"), option("ignore-whitespace", "ignoreWhitespace|options.ignoreWhitespace")]),
    Method::new("compareSnapshots", "snapshot compare").pick("comparison").fields(&[arg(0, "snapshotId1|id1"), arg(1, "snapshotId2|id2")]),
    Method::new("compareSnapshotWithGitCommit", "git compare").fields(&[arg(0, "snapshotId|id"), arg(1, "commitHash"), option("files", "includeFileList")]),
    Method::new("createBranch", "git branch").fields(&[arg(0, "name"), option("checkout", "checkout")]),
    Method::new("createGitCommitFromSnapshot", "git commit").fields(&[arg(0, "snapshotId|id"), option("message", "commitMessage"), option("branch", "createBranch"), option("include-untracked", "includeUntracked")]),
    Method::new("createWorktree", "worktree add").fields(&[arg(0, "path"), optional_arg(1, "branch"), option("from", "from"), option("detach", "detach"), option("include", "include"), option("no-packages", "noPackages"), option("no-setup", "noSetup")]),
    Method::new("deleteBranch", "git delete-branch").fields(&[arg(0, "name"), option("force", "force")]),
    Method::new("deleteSnapshot", "snapshot delete").fields(&[SNAPSHOT_ID]),
    Method::new("editSnapshotNotes", "filter edit-notes").fields(&[SNAPSHOT_ID, optional_arg(1, "notes")]),
    Method::new("editSnapshotTags", "filter edit-tags").fields(&[SNAPSHOT_ID, option("tags", "tags")]),
    Method::new("editTaskReference", "filter edit-task").fields(&[SNAPSHOT_ID, optional_arg(1, "taskReference")]),
    Method::of_extension("enhancedChunkFile"),
    Method::extension_or("enhancedSearch", &FIND).fields(FIND_FIELDS),
    Method::new("exportConfig", "config export").fields(&[arg(0, "filePath"), option("format", "format")]),
    Method::new("exportSnapshot", "utility export").pick("export").fields(&[SNAPSHOT_ID, option("format", "format"), option("output", "outputPath")]),
    Method::new("exportSnapshotFile", "files export").fields(&[arg(0, "snapshotId|id"), arg(1, "filePath"), arg(2, "outputPath"), option("format", "format"), option("metadata", "includeMetadata")]),
    Method::new("explainLines", "why").fields(&[arg(0, "place|filePath|file")]),
    Method::own("filterSnapshots", &FILTER).fields(&[option("tags", "filter.tags|filter.tag|tags|tag"), option("favorites", "filter.favorites|filter.favorite|filter.isFavorite|favorites|favorite|isFavorite"), option("since", "filter.dateRange.from|filter.dateRange.start|filter.startDate|filter.since|dateRange.from|dateRange.start|startDate|since"), option("until", "filter.dateRange.to|filter.dateRange.end|filter.endDate|filter.until|dateRange.to|dateRange.end|endDate|until"), option("search", "filter.searchText|filter.search|searchText|search"), option("files", "filter.files|filter.filePath|filter.file|files|filePath|file").all_when_empty(), option("branch", "filter.gitBranch|filter.branch|gitBranch|branch"), option("limit", "filter.limit|limit"), option("offset", "filter.offset|offset")]),
    Method::new("forgetAgentRequest", "agent forget").fields(&[arg(0, "id|requestId")]),
    Method::new("getAgentRequests", "agent requests").pick("requests").fields(&[option("limit", "limit"), option("file", "filePath|file")]),
    Method::new("getAgentSteps", "agent steps").pick("steps").fields(&[option("limit", "limit"), option("session", "session"), option("file", "filePath|file")]),
    Method::new("getAutoSnapshotRules", "rules list"),
    Method::own("getChangeCounts", &COUNTS).fields(&[option("ids", "ids")]),
    Method::of_extension("getChunkContext"),
    Method::of_extension("getChunkDependencies"),
    Method::of_extension("getChunkMetadata"),
    Method::own("getChangedLines", &LINES).pick("lines").fields(&[arg(0, "snapshotId|id"), arg(1, "filePath"), arg(2, "text").may_be_blank()]),
    Method::new("getConfig", "config get").fields(&[optional_arg(0, "key")]),
    Method::new("getConfigSchema", "config list"),
    Method::of_extension("getCurrentState"),
    Method::new("getFileHistory", "files history").fields(&[arg(0, "filePath"), option("limit", "limit"), option("since", "since"), option("content", "includeContent"), option("sort-order", "sortOrder")]),
    Method::own("getFileChanges", &FILE_CHANGES),
    Method::new("getGitBranchInfo", "git info"),
    Method::own("getHistory", &HISTORY),
    Method::new("getLogs", "diagnostics logs").fields(&[option("lines", "lines"), option("level", "level"), option("since", "since")]),
    Method::own("getPiecesWithoutVector", &UNREAD).fields(&[arg(0, "model"), option("snapshots", "snapshotIds"), option("limit", "limit")]),
    Method::new("getPerformanceMetrics", "diagnostics performance").fields(&[option("history", "includeHistory"), option("time-range", "timeRange")]),
    Method::new("getSnapshot", "snapshot show").pick("snapshot").fields(&[SNAPSHOT_ID]),
    Method::own("getSnapshotChanges", &CHANGES).pick("changes").fields(&[SNAPSHOT_ID]),
    Method::new("getSnapshotFile", "files show").fields(&[arg(0, "snapshotId|id"), arg(1, "filePath"), option("content", "includeContent")]),
    Method::own("getSnapshotFileContent", &FILE_TEXT).pick("content").fields(&[arg(0, "snapshotId|id"), arg(1, "filePath")]),
    Method::new("getSnapshots", "snapshot list").pick("snapshots").fields(&[option("tags", "filter.tags|filter.tag|tags|tag"), option("favorites", "filter.favorites|filter.favorite|filter.isFavorite|favorites|favorite|isFavorite"), option("since", "filter.dateRange.start|filter.dateRange.from|filter.startDate|filter.since|dateRange.start|dateRange.from|startDate|since"), option("until", "filter.dateRange.end|filter.dateRange.to|filter.endDate|filter.until|dateRange.end|dateRange.to|endDate|until"), option("search", "filter.search|filter.searchText|search|searchText"), option("file", "filter.filePath|filter.file|filePath|file"), option("limit", "filter.limit|limit")]),
    Method::new("getStatus", "status"),
    Method::new("getStoreStats", "store stats"),
    Method::new("getSystemInfo", "diagnostics system"),
    Method::new("getWorkspaceInfo", "workspace info").pick("workspace"),
    Method::new("healthCheck", "diagnostics health"),
    Method::new("importConfig", "config import").fields(&[arg(0, "filePath"), option("merge", "merge")]),
    Method::extension_or("indexSnapshots", &PREPARE).fields(&[option("snapshots", "snapshotIds")]),
    Method::new("installGitHooks", "git install-hooks").fields(&[option("upgrade", "upgrade")]),
    Method::new("listBranches", "git branches"),
    Method::of_extension("listChunks"),
    Method::new("listProjectCopies", "copy list").fields(&[option("details", "details")]),
    Method::new("listSnapshotFiles", "files list").fields(&[arg(0, "snapshotId|id"), option("changed-only", "changedOnly"), option("content", "includeContent"), option("pattern", "pattern"), option("sort-by", "sortBy"), option("sort-order", "sortOrder")]),
    Method::new("listWorktrees", "worktree list").fields(&[option("details", "details")]),
    Method::new("mergeProjectCopy", "copy merge").fields(&[optional_arg(0, "name"), option("dry-run", "dryRun")]),
    Method::new("navigateSnapshot", "snapshot navigate").pick("navigation").fields(&[arg(0, "direction")]),
    Method::new("prepareProjectCopies", "copy prepare").fields(&[option("count", "count"), option("include", "include"), option("no-packages", "noPackages")]),
    Method::new("prepareWorktrees", "worktree prepare").fields(&[option("count", "count"), option("include", "include"), option("no-packages", "noPackages")]),
    Method::own("prepareSearch", &PREPARE).fields(&[option("snapshots", "snapshotIds")]),
    Method::own("previewRestore", &PREVIEW).fields(&[SNAPSHOT_ID, option("files", "selectedFiles|files")]),
    Method::new("removeAutoSnapshotRule", "rules remove").fields(&[RULE_ID]),
    Method::new("removeProjectCopy", "copy remove").fields(&[arg(0, "name"), option("force", "force"), option("no-backup", "noBackup")]),
    Method::new("removeWorktree", "worktree remove").fields(&[arg(0, "path"), option("force", "force"), option("no-backup", "noBackup")]),
    Method::new("resetConfig", "config reset").fields(&[optional_arg(0, "key")]),
    Method::new("restoreProjectCopy", "copy restore").fields(&[optional_arg(0, "name"), option("as", "as"), option("path", "path")]),
    Method::new("restoreSnapshot", "snapshot restore").fields(&[SNAPSHOT_ID, option("backup", "options.backup|options.createBackupSnapshot|backup|createBackupSnapshot"), option("files", "options.selectedFiles|options.files|selectedFiles|files")]),
    Method::new("restoreSnapshotFile", "files restore").fields(&[arg(0, "snapshotId|id"), arg(1, "filePath"), option("to", "targetPath"), option("backup", "createBackup")]),
    Method::new("restoreWorktree", "worktree restore").fields(&[optional_arg(0, "removed|id"), option("path", "path")]),
    Method::new("runDiagnostics", "diagnostics run").fields(&[option("system", "includeSystemInfo"), option("snapshots", "checkSnapshots"), option("git", "checkGit"), option("config", "checkConfiguration")]),
    Method::own("saveVectors", &SAVE_VECTORS).fields(&[arg(0, "model"), option("keys", "keys"), option("vectors", "vectors")]),
    Method::own("searchCode", &FIND).fields(FIND_FIELDS),
    Method::extension_or("searchSnapshots", &FIND).pick("results").fields(FIND_FIELDS),
    Method::new("setConfig", "config set").fields(&[arg(0, "key"), arg(1, "value").may_be_blank()]),
    Method::new("settleProjectCopy", "copy settle").fields(&[arg(0, "filePath|file"), option("copy", "name"), option("keep", "keep")]),
    Method::own("streamLogs", &STREAM_LOGS),
    Method::new("switchBranch", "git checkout").fields(&[arg(0, "name")]),
    Method::new("takeFromProjectCopy", "copy take").fields(&[optional_arg(0, "from"), option("copy", "name"), option("dry-run", "dryRun")]),
    Method::new("takeSnapshot", "snapshot create").fields(&[optional_arg(0, "description"), option("tags", "tags"), option("notes", "notes"), option("task-ref", "taskReference"), option("favorite", "isFavorite"), option("selective", "isSelective"), option("files", "selectedFiles").all_when_empty(), option("if-changed", "skipUnchanged")]),
    Method::new("testAutoSnapshotRule", "rules test").fields(&[arg(0, "pattern"), option("paths", "samplePaths"), option("path", "testPath|path")]),
    Method::new("toggleAutoSnapshotRule", "rules toggle").fields(&[RULE_ID, option("enabled", "enabled")]),
    Method::new("toggleFavoriteStatus", "filter favorite").fields(&[SNAPSHOT_ID, option("favorite", "isFavorite")]),
    Method::new("undoAgentStep", "agent undo").fields(&[arg(0, "id|stepId|requestId"), option("turn", "wholeTurn"), option("dry-run", "dryRun"), option("skip-conflicts", "skipConflicts")]),
    Method::new("uninstallGitHooks", "git uninstall-hooks"),
    Method::new("updateAutoSnapshotRule", "rules update").fields(&[RULE_ID, option("pattern", "updates.pattern|pattern"), option("interval", "updates.intervalMinutes|intervalMinutes"), option("description", "updates.description|description"), option("tags", "updates.tags|tags"), option("enabled", "updates.enabled|enabled")]),
    Method::new("updateProjectCopy", "copy update").fields(&[optional_arg(0, "name"), option("dry-run", "dryRun")]),
    Method::new("updateSnapshotMetadata", "snapshot edit").fields(&[SNAPSHOT_ID, option("description", "updates.description|metadata.description|description"), option("tags", "updates.tags|metadata.tags|tags"), option("notes", "updates.notes|metadata.notes|notes"), option("task-ref", "updates.taskReference|metadata.taskReference|taskReference"), option("favorite", "updates.isFavorite|metadata.isFavorite|isFavorite")]),
    Method::new("validateConfig", "config validate"),
    Method::new("validateSnapshot", "utility validate").pick("validation").fields(&[SNAPSHOT_ID]),
];

const FIND_FIELDS: &[Field] = &[
    arg(0, "query"),
    option("snapshots", "snapshotIds"),
    option("languages", "languages"),
    option("limit", "limit"),
    option("threshold", "scoreThreshold"),
    option("model", "model"),
    option("vector", "vector"),
];

fn find_method(name: &str) -> Result<&'static Method> {
    if name.is_empty() {
        bail!("API method must be a non-empty string");
    }
    let found = METHODS.iter().find(|method| method.name == name);
    found.with_context(|| {
        format!(
            "API method \"{name}\" is not allowed. \"codelapse api --list\" shows the ones there are."
        )
    })
}

/// Turns the data into what the command line would have given.
fn fill_call(call: &mut Call, method: &Method, data: &Value) -> Result<()> {
    for field in method.fields {
        let value = field.find(data);
        match field.to {
            Target::Arg { index, need } => {
                let is_blank =
                    |value: &Value| value.as_str().is_some_and(|text| text.trim().is_empty());
                let is_missing = match need {
                    Need::Nothing => false,
                    Need::Anything => value.is_none(),
                    Need::Text => value.is_none_or(is_blank),
                };
                if is_missing {
                    bail!(
                        "Missing or invalid \"{}\": expected a non-empty string.",
                        field.name()
                    );
                }
                if call.args.len() <= index {
                    call.args.resize(index + 1, String::new());
                }
                call.args[index] = value.map(json::as_text).unwrap_or_default();
            }
            Target::Option {
                name,
                all_when_empty,
            } => {
                let given = match value {
                    None => continue,
                    Some(Value::Array(items)) if items.is_empty() && all_when_empty => continue,
                    Some(Value::Bool(false)) => {
                        call.options.insert(format!("no-{name}"), Given::default());
                        continue;
                    }
                    Some(Value::Bool(true)) => Given::default(),
                    Some(Value::Array(items)) => read_list(name, items)?,
                    Some(value) => Given {
                        text: json::as_text(value),
                        list: None,
                    },
                };
                call.options.insert(name.into(), given);
            }
        }
    }
    Ok(())
}

fn read_list(name: &str, items: &[Value]) -> Result<Given> {
    let texts: Option<Vec<_>> = items
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect();
    let texts = texts.with_context(|| format!("Invalid \"{name}\": expected a list of texts."))?;
    Ok(Given {
        text: texts.join(","),
        list: Some(texts),
    })
}

pub struct Outcome {
    pub result: Value,
    /// It was tried, and the result tells what went wrong.
    pub failed: bool,
}

/// Only the extension can judge the quality of code.
fn wants_filter(data: &Value) -> bool {
    let filter = data.get("filterCriteria").and_then(Value::as_object);
    filter.is_some_and(|filter| !filter.is_empty())
}

/// Does one thing.
pub fn call_method(session: &Session, name: &str, data: &Value) -> Result<Outcome> {
    let method = find_method(name)?;
    let mut answer = None;
    let command = match method.work {
        Work::Named(name) => find_command(&name.split(' ').collect::<Vec<_>>()),
        Work::Own(command) => Some(command),
        Work::Extension => {
            answer = Some(extension::ask(session, name, data.clone())?);
            None
        }
        Work::ExtensionOr(command) => match extension::ask(session, name, data.clone()) {
            Err(Failure::NotThere(_)) if !wants_filter(data) => Some(command),
            result => {
                answer = Some(result?);
                None
            }
        },
    };
    let Some(command) = command else {
        let result = answer.unwrap_or_default();
        return Ok(Outcome {
            failed: result.get("success") == Some(&Value::Bool(false)),
            result,
        });
    };
    let mut call = Call::new(command, session);
    call.from_api = true;
    fill_call(&mut call, method, data)?;
    let mut reply = (command.run)(&call)?;
    let result = match method.pick {
        "" => Value::Object(reply.fields),
        name => reply.fields.remove(name).unwrap_or_default(),
    };
    Ok(Outcome {
        result,
        failed: reply.failed,
    })
}

// ---- Methods without a command ----

static FIND: Command = Command::new("searchCode", "", "", run_find);
static PREPARE: Command = Command::new("prepareSearch", "", "", run_prepare);
static UNREAD: Command = Command::new("getPiecesWithoutVector", "", "", run_unread);
static SAVE_VECTORS: Command = Command::new("saveVectors", "", "", run_save_vectors);
static FILTER: Command = Command::new("filterSnapshots", "", "", run_filter);
static PREVIEW: Command = Command::new("previewRestore", "", "", run_preview);
static CHANGES: Command = Command::new("getSnapshotChanges", "", "", run_changes);
static COUNTS: Command = Command::new("getChangeCounts", "", "", run_counts);
static FILE_CHANGES: Command = Command::new("getFileChanges", "", "", run_file_changes);
static HISTORY: Command = Command::new("getHistory", "", "", run_history);
static LINES: Command = Command::new("getChangedLines", "", "", run_lines);
static FILE_TEXT: Command = Command::new("getSnapshotFileContent", "", "", run_file_text);
static STREAM_LOGS: Command = Command::new("streamLogs", "", "", run_stream_logs);

fn run_changes(call: &Call) -> Result<Reply> {
    let store = call.open(Access::Read)?;
    let snapshot = store.find_snapshot(call.arg(0))?;
    Ok(Reply::new().with("changes", show::changes(changes(&store, snapshot)?)))
}

/// Every snapshot, and the one the folder reflects, from one look at the store.
/// The extension asks this after every change.
fn run_history(call: &Call) -> Result<Reply> {
    let store = call.open(Access::Read)?;
    let current = store.snapshot(&store.current().id);
    Ok(Reply::new()
        .with("snapshots", show::snapshots(store.snapshots()))
        .with(
            "currentSnapshot",
            current.map(|snapshot| snapshot.id.as_str()),
        ))
}

/// How many files changed with each snapshot, for all or the named ones. One
/// that cannot be read gets an error in place of the numbers.
fn run_counts(call: &Call) -> Result<Reply> {
    let store = call.open(Access::Read)?;
    let ids: HashSet<String> = call.list("ids").into_iter().collect();
    let is_asked = |snapshot: &&Snapshot| !call.has("ids") || ids.contains(&snapshot.id);
    let asked: Vec<_> = store.snapshots().iter().filter(is_asked).collect();
    let counts = count_changes(&store, &asked).into_iter().map(|counts| {
        counts.map_or_else(
            |err| json!({ "error": format!("{err:#}") }),
            |Counts {
                 added,
                 modified,
                 deleted,
             }| json!({ "added": added, "modified": modified, "deleted": deleted }),
        )
    });
    let ids = asked.iter().map(|snapshot| snapshot.id.clone());
    Ok(Reply::new().with("counts", Object::from_iter(ids.zip(counts))))
}

/// In which full snapshots each path was added, changed or deleted, as positions
/// in the list of their ids.
fn run_file_changes(call: &Call) -> Result<Reply> {
    let store = call.open(Access::Read)?;
    let is_full = |snapshot: &&Snapshot| !snapshot.is_selective;
    let full: Vec<_> = store.snapshots().iter().filter(is_full).collect();
    let ids: Vec<_> = full.iter().map(|snapshot| snapshot.id.as_str()).collect();
    Ok(Reply::new()
        .with("ids", ids)
        .with("files", json!(file_changes(&store, &full))))
}

/// Null when it is not there, or not text. getSnapshotFile returns any file.
fn run_file_text(call: &Call) -> Result<Reply> {
    let data = file_data(call)?;
    Ok(Reply::new().with("content", data.as_deref().and_then(as_text)))
}

/// Which lines of a text are new since a snapshot, as ranges without their end,
/// and after which lines others are gone, with -1 for before the first. Null when the snapshot has no text to
/// compare with. An editor asks this while someone types.
fn run_lines(call: &Call) -> Result<Reply> {
    let data = file_data(call)?;
    let lines = data.as_deref().and_then(as_text).map(|old| {
        let hunks = LineDiff::new(old, call.arg(2), false).hunks(0);
        let added = hunks.iter().map(|hunk| &hunk.new);
        let added = added.filter(|new| !new.is_empty());
        let gone = hunks.iter().filter(|hunk| !hunk.old.is_empty());
        json!({
            "added": Vec::from_iter(added.map(|new| [new.start, new.end])),
            "goneAfter": Vec::from_iter(gone.map(|hunk| hunk.new.start as i64 - 1)),
        })
    });
    Ok(Reply::new().with("lines", lines))
}

fn file_data(call: &Call) -> Result<Option<Vec<u8>>> {
    let store = call.open(Access::Read)?;
    let snapshot = store.find_snapshot(call.arg(0))?;
    path::inside(call.workspace(), call.arg(1))
        .and_then(|path| store.find_file(&snapshot.root, &path))
        .map(|entry| store.objects.get(&entry.hash))
        .transpose()
}

fn run_stream_logs(_: &Call) -> Result<Reply> {
    bail!("One answer cannot hold a stream. Use \"codelapse diagnostics logs --follow\".")
}

// ---- Commands ----

pub fn run_api(call: &Call) -> Result<Reply> {
    if call.has("list") {
        let methods: Value = METHODS.iter().map(Method::describe).collect();
        return Ok(Reply::new().with("methods", methods));
    }
    let data = match call.text("data") {
        None | Some("") => json!({}),
        Some(text) => json::parse(text).map_err(|err| anyhow!("What --data gives is {err}"))?,
    };
    let outcome = call_method(call.session, call.arg(0), &data)?;
    Ok(Reply::new().with("result", outcome.result))
}

pub fn run_batch(call: &Call) -> Result<Reply> {
    let typed = call.arg(0);
    let mut file = json::read_file(&call.session.typed_path(typed), typed)?;
    if let Some(inner) = file.as_object_mut() {
        file = inner.remove("commands").unwrap_or_default();
    }
    let Value::Array(commands) = file else {
        bail!(
            r#"Batch file must contain an array of command objects, either as a top-level array [{{ "method": "name", "data": {{ ... }} }}] or wrapped as {{ "commands": [{{ "method": "name", "data": {{ ... }} }}] }}"#
        );
    };
    // Nothing runs when one of them cannot.
    for (i, command) in commands.iter().enumerate() {
        check_batch_command(i, command)?;
    }
    let mut failures = 0;
    let mut results = Vec::with_capacity(commands.len());
    for command in &commands {
        let result = run_batch_command(call.session, command);
        failures += usize::from(!json::is_true(&result, "success"));
        results.push(result);
    }
    let mut reply = Reply::new()
        .with("total", commands.len())
        .with("failed", failures)
        .with("results", results);
    if failures > 0 {
        reply.fail();
    }
    Ok(reply)
}

fn check_batch_command(index: usize, command: &Value) -> Result<()> {
    if !command.is_object() {
        bail!("Batch command at index {index} must be an object");
    }
    let method = json::text(command, "method");
    if method.trim().is_empty() {
        bail!("Batch command at index {index} must include a non-empty \"method\" string");
    }
    find_method(method)?;
    if command.get("data").is_some_and(|data| !data.is_object()) {
        bail!("Batch command at index {index} has invalid \"data\": expected an object");
    }
    Ok(())
}

fn run_batch_command(session: &Session, command: &Value) -> Value {
    let method = json::text(command, "method");
    let data = command.get("data");
    let mut shown = json!({ "method": method });
    if let Some(data) = data {
        shown["data"] = data.clone();
    }
    match call_method(session, method, data.unwrap_or(&json!({}))) {
        Err(err) => json!({ "command": shown, "success": false, "error": format!("{err:#}") }),
        Ok(Outcome {
            result,
            failed: false,
        }) => {
            json!({ "command": shown, "success": true, "result": result })
        }
        Ok(Outcome {
            result,
            failed: true,
        }) => {
            let reason = failure_text(&result);
            json!({ "command": shown, "success": false, "result": result, "error": reason })
        }
    }
}

fn failure_text(result: &Value) -> String {
    let text = error_text(result);
    if !text.is_empty() {
        return text.to_owned();
    }
    let number = |names: [&str; 2]| {
        let mut found = names.into_iter().filter_map(|name| result.get(name));
        found.find(|value| value.is_number())
    };
    let failed = number(["failedOperations", "failedQueries"]);
    let total = number(["totalOperations", "totalQueries"]);
    match (failed, total) {
        (Some(failed), Some(total)) => format!("{failed} of {total} item(s) failed"),
        _ => "command failed".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_method_has_its_command() {
        for method in METHODS {
            let Work::Named(name) = method.work else {
                continue;
            };
            let command = find_command(&name.split(' ').collect::<Vec<_>>());
            let command = command.unwrap_or_else(|| panic!("{}: {name}", method.name));
            for field in method.fields {
                if let Target::Arg { index, .. } = field.to {
                    assert!(
                        index < command.arg_count(),
                        "{}: {}",
                        method.name,
                        field.from
                    );
                }
            }
        }
    }
}
