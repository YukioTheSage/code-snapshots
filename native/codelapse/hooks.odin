package codelapse

import "core:os"
import "core:strings"

// Git hooks that take a snapshot before a rebase, a merge and a push. They
// never stop git: if the snapshot fails, they say so and git goes on. A hook
// that was there is kept as <hook>.codelapse-original and runs first; what it
// answers counts.
//
// Git runs none for a fast-forward merge, and none with --no-verify.

HOOK_MARK :: "# codelapse-managed-hook"

Hook :: struct {
	name, operation, description: string,
}

HOOKS := []Hook {
	{"pre-rebase", "pre-rebase", "Snapshot before git rebase"},
	{"pre-merge-commit", "pre-merge", "Snapshot before git merge"},
	{"pre-push", "pre-push", "Snapshot before git push"},
}

HOOK_TEXT :: `#!/bin/sh
# codelapse-managed-hook
# Installed by "codelapse git install-hooks"; removed by "codelapse git uninstall-hooks".
HOOKS_DIR=$(dirname "$0")
if [ -x "$HOOKS_DIR/@NAME.codelapse-original" ]; then
  "$HOOKS_DIR/@NAME.codelapse-original" "$@" || exit $?
fi
CODELAPSE=@PROGRAM
[ -x "$CODELAPSE" ] || CODELAPSE=codelapse
"$CODELAPSE" git auto-commit @OPERATION --description "@DESCRIPTION" </dev/null >/dev/null 2>&1 || echo "codelapse: @OPERATION snapshot failed (git continues)" >&2
exit 0
`

hooks_folder :: proc(call: ^Call) -> (folder: string, err: Error) {
	need_repository(call) or_return
	text := run_git(call.workspace, {"rev-parse", "--git-path", "hooks"}) or_return
	folder = strings.trim_space(text)
	if strings.has_prefix(folder, "~") || folder == "" {
		return "", errorf("Cannot tell where git keeps its hooks: %q", folder)
	}
	return folder if is_full_path(folder) else join_path(call.workspace, folder), nil
}

is_our_hook :: proc(path: string) -> bool {
	lines := strings.split_lines_n(read_text(path), 3)
	return len(lines) > 1 && lines[1] == HOOK_MARK
}

exists :: proc(path: string) -> bool {
	stat, _ := fs_lstat(path)
	return stat.kind != .None
}

json_hook :: proc(j: ^Json, hook, action: string) {
	json_begin(j, '{')
	json_field(j, "hook", hook)
	json_field(j, "action", action)
	json_end(j, '}')
}

run_install_hooks :: proc(call: ^Call) -> Error {
	folder := hooks_folder(call) or_return
	program, program_err := os.get_executable_path(context.allocator)
	if program_err != nil {
		return errorf("Cannot tell where this program is: %v", program_err)
	}
	when ODIN_OS == .Windows {
		program, _ = strings.replace_all(program, "\\", "/")
	}
	quoted, _ := strings.replace_all(program, "'", `'\''`)
	quoted = strings.concatenate({"'", quoted, "'"})

	// Everything is checked before anything is changed.
	for hook in HOOKS {
		path := join_path(folder, hook.name)
		original := strings.concatenate({path, ".codelapse-original"})
		if exists(original) && !exists(path) {
			return errorf("Refusing to install hooks: %s is missing but %s is there", path, original)
		}
		if exists(original) && !is_our_hook(path) {
			return errorf("Refusing to install hooks: %s is not from CodeLapse, and %s is there already", path, original)
		}
	}
	if err := make_dirs(folder); err != .None {
		return errorf("Cannot create %s: %s", folder, fs_error_text(err))
	}
	json_begin(&call.reply, '[', "results")
	for hook in HOOKS {
		path := join_path(folder, hook.name)
		action := "installed"
		if exists(path) {
			action = "upgraded"
			if !is_our_hook(path) {
				action = "chained"
				if err := fs_rename(path, strings.concatenate({path, ".codelapse-original"})); err != .None {
					return errorf("Cannot rename %s: %s", path, fs_error_text(err))
				}
			}
		}
		text, _ := strings.replace_all(HOOK_TEXT, "@NAME", hook.name)
		text, _ = strings.replace_all(text, "@OPERATION", hook.operation)
		text, _ = strings.replace_all(text, "@DESCRIPTION", hook.description)
		text, _ = strings.replace_all(text, "@PROGRAM", quoted)
		if err := write_file_safely(path, transmute([]u8)text, folder, FS_MODE_EXEC); err != .None {
			return errorf("Cannot write %s: %s", path, fs_error_text(err))
		}
		json_hook(&call.reply, hook.name, action)
	}
	json_end(&call.reply, ']')
	return nil
}

// Leaves every hook that is not from CodeLapse as it is.
run_uninstall_hooks :: proc(call: ^Call) -> Error {
	folder := hooks_folder(call) or_return
	json_begin(&call.reply, '[', "results")
	for hook in HOOKS {
		path := join_path(folder, hook.name)
		if !exists(path) || !is_our_hook(path) {
			json_hook(&call.reply, hook.name, "unchanged")
			continue
		}
		if err := fs_remove(path); err != .None {
			return errorf("Cannot remove %s: %s", path, fs_error_text(err))
		}
		json_hook(&call.reply, hook.name, "removed")
		original := strings.concatenate({path, ".codelapse-original"})
		if exists(original) {
			if err := fs_rename(original, path); err != .None {
				return errorf("Cannot rename %s: %s", original, fs_error_text(err))
			}
			json_hook(&call.reply, hook.name, "restored")
		}
	}
	json_end(&call.reply, ']')
	return nil
}
