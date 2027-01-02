//! The programs whose agents CodeLapse can follow. Each runs commands of the
//! user, called hooks, before and after a tool is used. `setup` puts
//! "codelapse agent hook" there, and `hook` is what that command does.

mod alert;
mod edits;
mod here;
pub mod hook;
pub mod setup;
mod sweep;

use crate::cli::call::{homes, is_same, is_top_of_drive};
use crate::git::{find_repository, is_linked_worktree};
use crate::path::parent;

/// How the command starts that is run as a hook.
pub const HOOK_COMMAND: &str = "codelapse agent hook";

pub struct Agent {
    /// As it is typed.
    pub name: &'static str,
    pub title: &'static str,
    /// The file in the project that lists its hooks.
    pub file: &'static str,
    layout: Layout,
    /// When it is told what, by the names this program has for it.
    events: &'static [&'static str],
    /// The events that come with a tool, of which this pattern picks some.
    tools: &'static str,
    /// More of them after which it is told what others changed.
    reads: &'static str,
    /// It gives a note to the model, and the reason if an edit is held.
    pub hears: bool,
    /// What the user has to know or do after the setup.
    pub note: &'static str,
}

/// How a hook is written down.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// {"matcher", "hooks": [{"type", "command", "timeout"}]}
    Groups,
    /// {"command", "timeout"}
    Plain,
    /// {"type", "bash", "powershell", "timeoutSec"}
    Shells,
}

pub static AGENTS: &[Agent] = &[
    Agent {
        name: "claude",
        title: "Claude Code",
        file: ".claude/settings.local.json",
        layout: Layout::Groups,
        events: &[
            "PreToolUse",
            "PostToolUse",
            "PostToolUseFailure",
            "UserPromptSubmit",
            "Stop",
            "SubagentStop",
        ],
        tools: "Bash|PowerShell|Monitor|Edit|MultiEdit|Write|NotebookEdit|mcp__.*",
        reads: "Read",
        hears: true,
        note: "Start Claude Code again in this project. The file is for you alone; do not commit it.",
    },
    Agent {
        name: "codex",
        title: "Codex",
        file: ".codex/hooks.json",
        layout: Layout::Groups,
        events: &[
            "PreToolUse",
            "PostToolUse",
            "UserPromptSubmit",
            "Stop",
            "SubagentStop",
            "Interrupt",
        ],
        tools: "",
        reads: "",
        hears: true,
        note: "Codex runs these hooks only once you trust them: start it in this project and type /hooks.",
    },
    Agent {
        name: "copilot",
        title: "GitHub Copilot CLI",
        file: ".github/hooks/codelapse.json",
        layout: Layout::Shells,
        events: &[
            "PreToolUse",
            "PostToolUse",
            "PostToolUseFailure",
            "UserPromptSubmit",
            "Stop",
        ],
        tools: "",
        reads: "",
        hears: true,
        note: "Start Copilot again in this project, and trust the folder when it asks. If you commit the file, it also counts for others; without CodeLapse it does nothing.",
    },
    GROK,
];

const GROK: Agent = Agent {
    name: "cursor",
    title: "Grok Build",
    file: ".cursor/hooks.json",
    layout: Layout::Plain,
    events: &[
        "preToolUse",
        "postToolUse",
        "postToolUseFailure",
        "beforeSubmitPrompt",
        "stop",
    ],
    tools: "",
    reads: "",
    hears: false,
    note: "Grok Build, which was called Cursor, runs these hooks only in a project that you trust. In its terminal app, type /hooks-trust.",
};

/// The terminal app of Grok Build runs the hooks of Claude Code, and hears what they say.
pub static GROK_IN_TERMINAL: Agent = Agent {
    hears: true,
    ..GROK
};

/// Cursor is called Grok Build since the end of 2026. What is saved, and the hooks that are
/// there, go on with the old name.
pub fn find(name: &str) -> Option<&'static Agent> {
    let name = if name == "grok" { "cursor" } else { name };
    AGENTS.iter().find(|agent| agent.name == name)
}

/// For messages: "claude, codex".
pub fn names() -> String {
    let names = AGENTS.iter().map(|agent| match agent.name {
        "cursor" => "grok",
        name => name,
    });
    names.collect::<Vec<_>>().join(", ")
}

/// The nearest folder where agents were set up. An agent can go into a folder of
/// the project that looks like a project itself, and its steps must not end up in
/// a store there. A worktree of such a project has files of its own, and gets its
/// own store.
pub fn project_of(folder: &str) -> Option<String> {
    let homes = homes();
    let above = std::iter::successors(Some(folder), |folder| Some(parent(folder)))
        .take_while(|folder| !is_top_of_drive(folder))
        .take_while(|folder| !homes.iter().any(|home| is_same(home, folder)));
    for folder in above {
        if setup::is_set_up(folder) {
            return Some(folder.to_owned());
        }
        if is_linked_worktree(folder) {
            // It names main/.git/worktrees/<name>.
            let main = find_repository(folder)?.git_dir;
            let main = parent(parent(parent(&main)));
            return setup::is_set_up(main).then(|| folder.to_owned());
        }
    }
    None
}
