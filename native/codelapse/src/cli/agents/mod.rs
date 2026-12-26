//! The programs whose agents CodeLapse can follow. Each runs commands of the
//! user, called hooks, before and after a tool is used. `setup` puts
//! "codelapse agent hook" there, and `hook` is what that command does.

pub mod hook;
pub mod setup;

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
        note: "Start Copilot again in this project, and trust the folder when it asks. If you commit the file, it also counts for others; without CodeLapse it does nothing.",
    },
    Agent {
        name: "cursor",
        title: "Cursor",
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
        note: "Cursor runs these hooks only in a project that you trust.",
    },
];

pub fn find(name: &str) -> Option<&'static Agent> {
    AGENTS.iter().find(|agent| agent.name == name)
}

/// For messages: "claude, codex".
pub fn names() -> String {
    let names: Vec<_> = AGENTS.iter().map(|agent| agent.name).collect();
    names.join(", ")
}
