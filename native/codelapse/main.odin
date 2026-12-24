package codelapse

import "core:fmt"
import "core:os"
import "core:strconv"
import "core:strings"
import "core:time"

VERSION :: #config(VERSION, "3.0.0-dev")

DEFAULT_TIMEOUT_MS :: 30_000

Config :: struct {
	location:        string,
	max_snapshots:   int,
	max_store_bytes: i64,
	max_file_bytes:  i64,
	add_commit_info: bool,
}

Options :: struct {
	json:       bool,
	silent:     bool,
	verbose:    bool,
	timeout_ms: int,
}

options: Options

Option :: struct {
	name:        string,
	short:       string,
	value:       string,
	description: string,
}

Command :: struct {
	name:        string,
	alias:       string,
	args:        string,
	description: string,
	options:     []Option,
	run:         proc(call: ^Call) -> Error,
}

// One parsed command line. The answer is written to `reply`, which already
// holds the opening of the JSON object.
Call :: struct {
	command:   ^Command,
	args:      [dynamic]string,
	flags:     map[string]string,
	workspace: string,
	config:    Config,
	store:     ^Store,
	reply:     Json,
}

GLOBAL_OPTIONS := []Option {
	{"json", "", "", "Print JSON (this is also the default)"},
	{"silent", "", "", "Print nothing; only the exit code tells the result"},
	{"verbose", "", "", "Print how long the command took"},
	{"timeout", "", "ms", "How long to wait for another CodeLapse command"},
	{"help", "h", "", "Show help"},
	{"version", "V", "", "Show the version"},
}

EDIT_OPTIONS := []Option {
	{"description", "d", "text", "New description"},
	{"tags", "t", "tags", "Comma-separated tags, replacing the old ones"},
	{"notes", "n", "notes", "New notes"},
	{"task-ref", "r", "ref", "New task reference"},
	{"favorite", "f", "", "Mark as favorite"},
	{"no-favorite", "", "", "Remove the favorite mark"},
}

COMMANDS := []Command {
	{"status", "", "", "Show the workspace and its snapshots", {}, run_status},
	{"snapshot create", "new", "[description]", "Create a new snapshot", {
		{"tags", "t", "tags", "Comma-separated tags"},
		{"notes", "n", "notes", "Snapshot notes"},
		{"task-ref", "r", "ref", "Task reference"},
		{"favorite", "f", "", "Mark as favorite"},
		{"selective", "s", "", "Save only the files named with --files"},
		{"files", "", "files", "Comma-separated files or folders"},
	}, run_create},
	{"snapshot list", "ls", "", "List all snapshots", {
		{"tags", "t", "tags", "Only snapshots with all these tags"},
		{"favorites", "f", "", "Only favorites"},
		{"limit", "l", "number", "Show at most this many, newest kept"},
		{"since", "", "date", "Only since a date (2026-01-31, or 1h, 2d, 1w)"},
		{"until", "", "date", "Only up to a date"},
		{"search", "", "text", "Only with this in the description, notes or tags"},
		{"file", "", "file", "Only snapshots that hold this file or folder"},
	}, run_list},
	{"snapshot show", "", "<id>", "Show a snapshot and its files", {
		{"files", "", "", "Also list what changed since the snapshot before it"},
		{"content", "", "file", "Also show one file"},
	}, run_show},
	{"snapshot restore", "", "<id>", "Restore a snapshot", {
		{"backup", "", "", "Always take a backup snapshot first"},
		{"files", "", "files", "Only these comma-separated files or folders"},
		{"yes", "y", "", "Accepted for older scripts; there is no question to skip"},
	}, run_restore},
	{"snapshot delete", "rm", "<id>", "Delete a snapshot", {
		{"yes", "y", "", "Accepted for older scripts; there is no question to skip"},
		{"force", "", "", "Accepted for older scripts; snapshots no longer depend on each other"},
	}, run_delete},
	{"snapshot compare", "diff", "<id1> <id2>", "Compare two snapshots", {
		{"files", "", "", "Leave out the line-by-line differences"},
	}, run_compare},
	{"snapshot navigate", "nav", "<direction>", "Move to the previous or next snapshot, without changing files", {}, run_navigate},
	{"snapshot edit", "", "<id>", "Change a snapshot's description, tags or notes", EDIT_OPTIONS, run_edit},
	{"files list", "", "<snapshotId>", "List the files in a snapshot", {
		{"changed-only", "", "", "Only files that changed since the snapshot before it"},
	}, run_files_list},
	{"files show", "", "<snapshotId> <filePath>", "Show one file from a snapshot", {}, run_files_show},
	{"git info", "", "", "Show the branch, commit and remote", {}, run_git_info},
	{"git branches", "", "", "List the branches", {}, run_git_branches},
	{"git branch", "", "<name>", "Create a branch", {
		{"checkout", "c", "", "Also switch to it"},
	}, run_git_branch},
	{"git checkout", "", "<name>", "Switch to a branch", {}, run_git_checkout},
	{"git delete-branch", "", "<name>", "Delete a branch", {
		{"force", "f", "", "Also when it is not merged"},
	}, run_git_delete_branch},
	{"git commit", "", "<snapshot-id>", "Make a git commit from a snapshot", {
		{"message", "m", "message", "Commit message"},
		{"branch", "b", "name", "Create a new branch for the commit"},
		{"include-untracked", "u", "", "Also files git does not track yet"},
		{"push", "p", "", "Push the commit"},
	}, run_git_commit},
	{"git auto-commit", "", "<operation>", "Take a snapshot before a git operation", {
		{"description", "d", "text", "Snapshot description"},
		{"include-untracked", "u", "", "Only recorded in the notes"},
	}, run_git_auto_commit},
	{"git compare", "", "<snapshot-id> <commit-hash>", "Compare a snapshot with a commit", {
		{"files", "f", "", "Also count lines and list the files by kind of change"},
	}, run_git_compare},
	{"git changes", "", "", "List files that differ from the last commit", {}, run_git_changes},
	{"git log", "", "", "List the last commits", {
		{"limit", "l", "number", "How many (default 10)"},
	}, run_git_log},
	{"config get", "", "[key]", "Show the settings, or one of them", {}, run_config_get},
	{"config set", "", "<key> <value>", "Change a setting", {}, run_config_set},
	{"config reset", "", "[key]", "Set everything, or one setting, back to its default", {}, run_config_reset},
	{"config list", "", "", "List all settings and their defaults", {}, run_config_list},
	{"config validate", "", "", "Check the settings", {}, run_config_validate},
	{"config export", "", "<file-path>", "Write the settings to a file, without keys and tokens", {
		{"format", "f", "format", "json or yaml"},
	}, run_config_export},
	{"config import", "", "<file-path>", "Read the settings from a file", {
		{"merge", "", "", "Keep the settings the file does not have"},
	}, run_config_import},
	{"store stats", "", "", "Show how many snapshots there are and the space they use", {}, run_stats},
	{"store verify", "", "", "Check every stored byte", {}, run_verify},
	{"store cleanup", "", "", "Free space no snapshot uses", {}, run_cleanup},
}

// In the Node CLI today, not here yet.
LATER_COMMANDS := []string{"search", "batch", "utility", "tag", "filter", "workspace", "auto"}

main :: proc() {
	load_crash_settings()
	os.exit(run(os.args[1:]))
}

run :: proc(args: []string) -> int {
	started := time.tick_now()
	options.timeout_ms = DEFAULT_TIMEOUT_MS
	call, early, ok := parse_args(args)
	if early {
		return 0 if ok else 1
	}
	json_begin(&call.reply, '{')
	json_field(&call.reply, "success", true)
	err := prepare(call)
	if err == nil {
		err = call.command.run(call)
	}
	close_store(call.store)
	if options.verbose {
		warn("%s took %.1f ms", call.command.name, time.duration_milliseconds(time.tick_since(started)))
	}
	if err != nil {
		call.reply = {}
		json_begin(&call.reply, '{')
		json_field(&call.reply, "success", false)
		json_field(&call.reply, "error", err.(string))
	}
	json_end(&call.reply, '}')
	if !options.silent && !print_out(strings.to_string(call.reply.out)) {
		return 1
	}
	return 0 if err == nil else 1
}

print_out :: proc(text: string) -> bool {
	rest := transmute([]u8)strings.concatenate({text, "\n"})
	for len(rest) > 0 {
		n, err := os.write(os.stdout, rest)
		if err != nil || n <= 0 {
			return false
		}
		rest = rest[n:]
	}
	return true
}

// ---- Command line ----

usage_error :: proc(format: string, args: ..any) {
	fmt.eprintf("error: ")
	fmt.eprintfln(format, ..args)
}

parse_args :: proc(args: []string) -> (call: ^Call, early, ok: bool) {
	call = new(Call)
	words := make([dynamic]string)
	Given :: struct {
		text:  string,
		value: string,
		// The value came as --name=value.
		joined: bool,
	}

	// The command is the first one or two words that are not options, so
	// global options may come before or after it.
	rest := make([dynamic]string)
	for i := 0; i < len(args); i += 1 {
		arg := args[i]
		if call.command != nil || strings.has_prefix(arg, "-") {
			append(&rest, arg)
			if call.command == nil && arg == "--timeout" && i + 1 < len(args) {
				i += 1
				append(&rest, args[i])
			}
			continue
		}
		append(&words, "snapshot" if arg == "snap" && len(words) == 0 else "git" if arg == "g" && len(words) == 0 else arg)
		call.command = find_command(words[:])
		if call.command == nil && (len(words) == 2 || !is_group(words[0])) {
			for later in LATER_COMMANDS {
				if words[0] == later {
					usage_error("'%s' is not part of the Odin program yet", later)
					return nil, true, false
				}
			}
			usage_error("unknown command '%s'", words[len(words) - 1])
			return nil, true, false
		}
	}

	wants_help := false
	only_args := false
	for i := 0; i < len(rest); i += 1 {
		arg := rest[i]
		if only_args || arg == "-" || !strings.has_prefix(arg, "-") {
			append(&call.args, arg)
			continue
		}
		if arg == "--" {
			only_args = true
			continue
		}
		name, value := arg, ""
		joined := false
		if equals := strings.index_byte(arg, '='); equals > 0 && strings.has_prefix(arg, "--") {
			name, value, joined = arg[:equals], arg[equals + 1:], true
		} else if !strings.has_prefix(arg, "--") && len(arg) > 2 {
			name, value, joined = arg[:2], arg[2:], true
		}
		option, found := find_option(call.command, name)
		if !found {
			usage_error("unknown option '%s'", name)
			return nil, true, false
		}
		if option.value == "" && joined {
			if strings.has_prefix(arg, "--") {
				usage_error("option '--%s' takes no value", option.name)
				return nil, true, false
			}
			// "-fs" means "-f -s".
			inject_at(&rest, i + 1, strings.concatenate({"-", value}))
			value = ""
		}
		if option.value != "" && !joined {
			i += 1
			if i >= len(rest) {
				usage_error("option '--%s <%s>' argument missing", option.name, option.value)
				return nil, true, false
			}
			value = rest[i]
		}
		switch option.name {
		case "json":
			options.json = true
		case "silent":
			options.silent = true
		case "verbose":
			options.verbose = true
		case "timeout":
			ms, number_ok := strconv.parse_int(value, 10)
			if !number_ok || ms <= 0 {
				usage_error("Invalid timeout \"%s\". Expected a positive number of milliseconds.", value)
				return nil, true, false
			}
			options.timeout_ms = ms
		case "version":
			print_out(VERSION)
			return nil, true, true
		case "help":
			wants_help = true
		case:
			call.flags[option.name] = value
		}
	}
	if wants_help || call.command == nil {
		print_help(words[:], call.command)
		return nil, true, wants_help || len(args) == 0
	}
	expected := strings.fields(call.command.args)
	for word, i in expected {
		if strings.has_prefix(word, "<") && i >= len(call.args) {
			usage_error("missing required argument '%s'", strings.trim(word, "<>"))
			return nil, true, false
		}
	}
	if len(call.args) > len(expected) {
		usage_error("too many arguments for '%s'. Put text with spaces in quotes.", call.command.name)
		return nil, true, false
	}
	return call, false, true
}

find_command :: proc(words: []string) -> ^Command {
	for &command in COMMANDS {
		parts := strings.fields(command.name)
		if len(parts) != len(words) || parts[0] != words[0] {
			continue
		}
		if len(words) == 1 || parts[1] == words[1] || (command.alias != "" && command.alias == words[1]) {
			return &command
		}
	}
	return nil
}

is_group :: proc(word: string) -> bool {
	for command in COMMANDS {
		if strings.has_prefix(command.name, strings.concatenate({word, " "})) {
			return true
		}
	}
	return false
}

find_option :: proc(command: ^Command, given: string) -> (Option, bool) {
	matches :: proc(option: Option, given: string) -> bool {
		if strings.has_prefix(given, "--") {
			return given[2:] == option.name
		}
		return option.short != "" && given[1:] == option.short
	}
	if command != nil {
		for option in command.options {
			if matches(option, given) {
				return option, true
			}
		}
	}
	for option in GLOBAL_OPTIONS {
		if matches(option, given) {
			return option, true
		}
	}
	return {}, false
}

print_help :: proc(words: []string, only: ^Command) {
	out := strings.builder_make()
	write_options :: proc(out: ^strings.Builder, list: []Option) {
		for option in list {
			left := fmt.aprintf("%s--%s%s", fmt.aprintf("-%s, ", option.short) if option.short != "" else "", option.name, fmt.aprintf(" <%s>", option.value) if option.value != "" else "")
			fmt.sbprintf(out, "  %-26s %s\n", left, option.description)
		}
	}
	if only != nil {
		fmt.sbprintf(&out, "Usage: codelapse %s %s\n\n%s\n", only.name, only.args, only.description)
		if len(only.options) > 0 {
			fmt.sbprintf(&out, "\nOptions:\n")
			write_options(&out, only.options)
		}
	} else {
		fmt.sbprintf(&out, "Usage: codelapse <command> [options]\n\nCommands:\n")
		for command in COMMANDS {
			if len(words) == 0 || strings.has_prefix(command.name, words[0]) {
				fmt.sbprintf(&out, "  %-36s %s\n", strings.trim_space(strings.concatenate({command.name, " ", command.args})), command.description)
			}
		}
	}
	fmt.sbprintf(&out, "\nOptions for every command:\n")
	write_options(&out, GLOBAL_OPTIONS)
	fmt.print(strings.to_string(out))
}

// ---- Workspace and settings ----

WORKSPACE_SIGNS := []string{".git", "package.json", ".snapshots", "tsconfig.json", ".vscode"}

find_workspace :: proc(start: string) -> string {
	dir := start
	for _ in 0 ..< 10 {
		for sign in WORKSPACE_SIGNS {
			if _, err := fs_stat(join_path(dir, sign)); err == .None {
				return dir
			}
		}
		parent := parent_path(dir)
		if parent == "" || parent == dir {
			break
		}
		dir = parent
	}
	return start
}

prepare :: proc(call: ^Call) -> Error {
	cwd, err := os.get_working_directory(context.allocator)
	if err != nil {
		return errorf("Cannot find the current folder: %v", err)
	}
	when ODIN_OS == .Windows {
		cwd, _ = strings.replace_all(cwd, "\\", "/")
	}
	if strings.trim_right(cwd, "/") == "" || strings.has_suffix(cwd, ":") || strings.has_suffix(cwd, ":/") {
		return "Refusing to use the top of the drive as the workspace. Run this inside a project folder."
	}
	call.workspace = find_workspace(cwd)
	if !strings.has_prefix(call.command.name, "config ") {
		call.config = load_config(call.workspace) or_return
	}
	return nil
}

// ---- Commands ----

open :: proc(call: ^Call, access: Access) -> Error {
	err: Error
	call.store, err = open_store(call.workspace, call.config, access)
	return err
}

split_list :: proc(text: string) -> []string {
	items := make([dynamic]string)
	for item in strings.split(text, ",") {
		trimmed := strings.trim_space(item)
		if trimmed != "" {
			append(&items, trimmed)
		}
	}
	return items[:]
}

chosen_files :: proc(call: ^Call) -> (files: []string, err: Error) {
	list := split_list(call.flags["files"])
	for &item in list {
		path, ok := workspace_path(call.workspace, item)
		if !ok {
			return nil, errorf("%s is not inside the workspace", item)
		}
		item = path
	}
	return list, nil
}

// A full path the way the system writes it.
shown_path :: proc(path: string) -> string {
	when ODIN_OS == .Windows {
		shown, _ := strings.replace_all(path, "/", "\\")
		return shown
	} else {
		return path
	}
}

run_status :: proc(call: ^Call) -> Error {
	open(call, .Read) or_return
	json_field(&call.reply, "connected", true)
	json_field(&call.reply, "mode", "standalone")
	json_field(&call.reply, "workspace", shown_path(call.workspace))
	json_field(&call.reply, "totalSnapshots", i64(len(call.store.snapshots)))
	json_name(&call.reply, "currentSnapshot")
	for snapshot in call.store.snapshots {
		if snapshot.id == call.store.current.id {
			json_text(&call.reply, snapshot.id)
			return nil
		}
	}
	strings.write_string(&call.reply.out, "null")
	return nil
}

run_create :: proc(call: ^Call) -> Error {
	files := chosen_files(call) or_return
	open(call, .Write) or_return
	description := call.args[0] if len(call.args) > 0 && call.args[0] != "" else "CLI snapshot"
	snapshot := create_snapshot(call.store, call.config, {
		description = description,
		tags = split_list(call.flags["tags"]),
		notes = call.flags["notes"],
		task_reference = call.flags["task-ref"],
		is_favorite = "favorite" in call.flags,
		is_selective = "selective" in call.flags || "files" in call.flags,
		selected_files = files,
	}) or_return
	json_snapshot(&call.reply, "snapshot", snapshot)
	json_field(&call.reply, "message", fmt.aprintf("Snapshot \"%s\" created successfully", description))
	json_skipped(&call.reply, snapshot.skipped)
	return nil
}

run_list :: proc(call: ^Call) -> Error {
	since: i64
	if text, given := call.flags["since"]; given {
		since = parse_since(text) or_return
	}
	until := max(i64)
	if text, given := call.flags["until"]; given {
		until = parse_since(text) or_return
		if len(text) == 10 && text[4] == '-' {
			// A day counts to its end.
			until += 24 * 3_600_000 - 1
		}
	}
	search := strings.to_lower(call.flags["search"])
	file := ""
	if typed, given := call.flags["file"]; given {
		ok: bool
		file, ok = workspace_path(call.workspace, typed)
		if !ok {
			return errorf("%s is not inside the workspace", typed)
		}
	}
	limit := 0
	if text, given := call.flags["limit"]; given {
		ok: bool
		limit, ok = strconv.parse_int(text, 10)
		if !ok || limit < 1 {
			return errorf("Invalid limit %q. Use a number of at least 1.", text)
		}
	}
	tags := split_list(call.flags["tags"])
	open(call, .Read) or_return
	kept := make([dynamic]Snapshot)
	outer: for snapshot in call.store.snapshots {
		if snapshot.timestamp < since || snapshot.timestamp > until || ("favorites" in call.flags && !snapshot.is_favorite) {
			continue
		}
		for tag in tags {
			found := false
			for own in snapshot.tags {
				found ||= own == tag
			}
			if !found {
				continue outer
			}
		}
		if search != "" && !mentions(snapshot, search) {
			continue
		}
		if file != "" {
			if _, found := find_entry(call.store, snapshot.root, file); !found {
				continue
			}
		}
		append(&kept, snapshot)
	}
	first := max(0, len(kept) - limit) if limit > 0 else 0
	json_begin(&call.reply, '[', "snapshots")
	for snapshot in kept[first:] {
		json_snapshot(&call.reply, "", snapshot)
	}
	json_end(&call.reply, ']')
	json_field(&call.reply, "total", i64(len(kept) - first))
	return nil
}

mentions :: proc(snapshot: Snapshot, search: string) -> bool {
	if strings.contains(strings.to_lower(snapshot.description), search) || strings.contains(strings.to_lower(snapshot.notes), search) {
		return true
	}
	for tag in snapshot.tags {
		if strings.contains(strings.to_lower(tag), search) {
			return true
		}
	}
	return false
}

parse_since :: proc(text: string) -> (ms: i64, err: Error) {
	bad := errorf("Invalid date format: %s. Use ISO string or relative format like \"1h\", \"2d\", \"1w\"", text)
	if len(text) > 1 {
		if amount, ok := strconv.parse_i64_of_base(text[:len(text) - 1], 10); ok && amount >= 0 {
			hours: i64
			switch text[len(text) - 1] {
			case 'h':
				hours = 1
			case 'd':
				hours = 24
			case 'w':
				hours = 24 * 7
			}
			if hours > 0 {
				return time.to_unix_nanoseconds(time.now()) / 1_000_000 - amount * hours * 3_600_000, nil
			}
		}
	}
	full := text
	if len(text) == 10 {
		full = strings.concatenate({text, "T00:00:00Z"})
	} else if len(text) == 19 {
		full = strings.concatenate({text, "Z"})
	}
	moment, used := time.iso8601_to_time_utc(full)
	if used == 0 || used != len(full) {
		return 0, bad
	}
	return time.to_unix_nanoseconds(moment) / 1_000_000, nil
}

// The full snapshot before this one, for "what changed" answers.
changes_since_before :: proc(store: ^Store, snapshot: ^Snapshot) -> (result: Comparison, err: Error) {
	before: ^Snapshot
	for &other in store.snapshots {
		if other.sequence < snapshot.sequence && !other.is_selective {
			before = &other
		}
	}
	if before != nil {
		return compare_snapshots(store, before, snapshot)
	}
	result.to = flatten_tree(store, snapshot.root) or_return
	append(&result.added, ..sorted_paths(result.to))
	return
}

run_show :: proc(call: ^Call) -> Error {
	open(call, .Read) or_return
	snapshot := find_snapshot(call.store, call.args[0]) or_return
	json_snapshot_with_files(&call.reply, "snapshot", call.store, snapshot^) or_return
	if "files" in call.flags {
		changes := changes_since_before(call.store, snapshot) or_return
		json_begin(&call.reply, '{', "changes")
		json_field(&call.reply, "added", changes.added[:])
		json_field(&call.reply, "modified", changes.modified[:])
		json_field(&call.reply, "deleted", changes.deleted[:])
		json_end(&call.reply, '}')
	}
	if path, given := call.flags["content"]; given {
		data := read_file_in(call, snapshot, path) or_return
		json_begin(&call.reply, '{', "fileContent")
		json_field(&call.reply, "filePath", path)
		json_content(&call.reply, "content", data)
		json_end(&call.reply, '}')
	}
	return nil
}

read_file_in :: proc(call: ^Call, snapshot: ^Snapshot, typed: string) -> (data: []u8, err: Error) {
	path, ok := workspace_path(call.workspace, typed)
	entry, found := find_entry(call.store, snapshot.root, path)
	if !ok || !found || entry.kind == .Dir {
		return nil, errorf("File %s not found in snapshot %s", typed, snapshot.id)
	}
	return get_object(call.store, entry.hash)
}

run_restore :: proc(call: ^Call) -> Error {
	files := chosen_files(call) or_return
	open(call, .Write) or_return
	result := restore_snapshot(call.store, call.config, call.args[0], {
		backup = "backup" in call.flags,
		files = files,
		has_files = "files" in call.flags,
	}) or_return
	json_field(&call.reply, "message", fmt.aprintf("Snapshot %s restored successfully", call.args[0]))
	json_field(&call.reply, "restoredFiles", i64(result.restored))
	json_field(&call.reply, "deletedFiles", i64(result.deleted))
	if result.backup_id != "" {
		json_field(&call.reply, "backupSnapshot", result.backup_id)
	}
	json_skipped(&call.reply, result.skipped[:])
	return nil
}

run_delete :: proc(call: ^Call) -> Error {
	open(call, .Write) or_return
	snapshot := find_snapshot(call.store, call.args[0]) or_return
	delete_record(call.store, strings.clone(snapshot.id)) or_return
	if err := collect_garbage(call.store); err != nil {
		warn("Warning: the space was not freed: %s", err.(string))
	}
	json_field(&call.reply, "message", fmt.aprintf("Snapshot %s deleted successfully", call.args[0]))
	return nil
}

run_compare :: proc(call: ^Call) -> Error {
	open(call, .Read) or_return
	a := find_snapshot(call.store, call.args[0]) or_return
	b := find_snapshot(call.store, call.args[1]) or_return
	result := compare_snapshots(call.store, a, b) or_return
	j := &call.reply
	json_begin(j, '{', "comparison")
	json_snapshot(j, "snapshot1", a^)
	json_snapshot(j, "snapshot2", b^)
	json_field(j, "addedFiles", result.added[:])
	json_field(j, "deletedFiles", result.deleted[:])
	json_field(j, "modifiedFiles", result.modified[:])
	json_begin(j, '{', "diffs")
	if "files" not_in call.flags {
		for path in result.modified {
			old := get_object(call.store, result.from[path].hash) or_return
			new := get_object(call.store, result.to[path].hash) or_return
			if is_text(old) && is_text(new) {
				json_field(j, path, unified_diff(path, string(old), string(new)))
			} else {
				json_field(j, path, fmt.aprintf("Binary file %s differs\n", path))
			}
		}
	}
	json_end(j, '}')
	json_end(j, '}')
	json_begin(j, '{', "summary")
	json_field(j, "addedFiles", i64(len(result.added)))
	json_field(j, "removedFiles", i64(len(result.deleted)))
	json_field(j, "modifiedFiles", i64(len(result.modified)))
	json_field(j, "identicalFiles", i64(result.identical))
	json_end(j, '}')
	return nil
}

run_navigate :: proc(call: ^Call) -> Error {
	direction := call.args[0]
	if direction != "previous" && direction != "next" {
		return "Direction must be \"previous\" or \"next\""
	}
	open(call, .Write) or_return
	snapshots := call.store.snapshots[:]
	if len(snapshots) == 0 {
		return "No snapshots available"
	}
	at := call.store.current.sequence
	if at == 0 {
		at = snapshots[len(snapshots) - 1].sequence
	}
	target: ^Snapshot
	for &snapshot in snapshots {
		if direction == "previous" && snapshot.sequence < at {
			target = &snapshot
		}
		if direction == "next" && snapshot.sequence > at && target == nil {
			target = &snapshot
		}
	}
	if target == nil {
		return errorf("No %s snapshot available", direction)
	}
	json_snapshot_with_files(&call.reply, "navigation", call.store, target^) or_return
	json_field(&call.reply, "message", fmt.aprintf("Navigated to %s snapshot", direction))
	return set_current(call.store, {target.id, target.sequence})
}

run_edit :: proc(call: ^Call) -> Error {
	open(call, .Write) or_return
	snapshot := find_snapshot(call.store, call.args[0]) or_return
	for name, value in call.flags {
		switch name {
		case "description":
			snapshot.description = value
		case "tags":
			snapshot.tags = split_list(value)
		case "notes":
			snapshot.notes = value
		case "task-ref":
			snapshot.task_reference = value
		case "favorite":
			snapshot.is_favorite = true
		case "no-favorite":
			snapshot.is_favorite = false
		}
	}
	save_record(call.store, snapshot^) or_return
	json_snapshot(&call.reply, "snapshot", snapshot^)
	json_field(&call.reply, "message", fmt.aprintf("Snapshot %s updated successfully", snapshot.id))
	return nil
}

run_files_list :: proc(call: ^Call) -> Error {
	open(call, .Read) or_return
	snapshot := find_snapshot(call.store, call.args[0]) or_return
	changes := changes_since_before(call.store, snapshot) or_return
	status: map[string]string
	for path in changes.added {
		status[path] = "added"
	}
	for path in changes.modified {
		status[path] = "modified"
	}
	j := &call.reply
	json_field(j, "snapshotId", call.args[0])
	json_begin(j, '[', "files")
	for path in sorted_paths(changes.to) {
		state := status[path] or_else "unchanged"
		if "changed-only" in call.flags && state == "unchanged" {
			continue
		}
		json_file(j, "", path, changes.to[path].size, snapshot.timestamp, state)
	}
	json_end(j, ']')
	json_field(j, "totalFiles", i64(len(changes.to)))
	json_field(j, "changedFiles", i64(len(status)))
	return nil
}

json_file :: proc(j: ^Json, name, path: string, size, modified: i64, status: string) {
	json_begin(j, '{', name)
	json_field(j, "path", path)
	json_field(j, "size", size)
	json_field(j, "modified", modified)
	json_field(j, "status", status)
	json_end(j, '}')
}

run_files_show :: proc(call: ^Call) -> Error {
	open(call, .Read) or_return
	snapshot := find_snapshot(call.store, call.args[0]) or_return
	data := read_file_in(call, snapshot, call.args[1]) or_return
	changes := changes_since_before(call.store, snapshot) or_return
	path, _ := workspace_path(call.workspace, call.args[1])
	status := "unchanged"
	for added in changes.added {
		if added == path {
			status = "added"
		}
	}
	for modified in changes.modified {
		if modified == path {
			status = "modified"
		}
	}
	j := &call.reply
	json_field(j, "snapshotId", call.args[0])
	json_field(j, "filePath", call.args[1])
	json_file(j, "file", path, i64(len(data)), snapshot.timestamp, status)
	json_content(j, "content", data)
	return nil
}

run_verify :: proc(call: ^Call) -> Error {
	open(call, .Read) or_return
	problems := verify_store(call.store)
	if len(problems) > 0 {
		return errorf("%d problems found:\n%s", len(problems), strings.join(problems[:], "\n"))
	}
	json_field(&call.reply, "message", fmt.aprintf("All %d snapshots are complete and undamaged", len(call.store.snapshots)))
	return nil
}

run_cleanup :: proc(call: ^Call) -> Error {
	open(call, .Write) or_return
	before := store_size(call.store)
	collect_garbage(call.store) or_return
	json_field(&call.reply, "freedBytes", before - store_size(call.store))
	json_field(&call.reply, "storeBytes", store_size(call.store))
	return nil
}

store_size :: proc(store: ^Store) -> (total: i64) {
	for pack in store.packs {
		total += pack.size
	}
	return
}

run_stats :: proc(call: ^Call) -> Error {
	open(call, .Read) or_return
	j := &call.reply
	snapshots := call.store.snapshots[:]
	oldest, newest, file_bytes: i64
	for snapshot, i in snapshots {
		oldest = snapshot.timestamp if i == 0 else min(oldest, snapshot.timestamp)
		newest = max(newest, snapshot.timestamp)
		file_bytes += snapshot.total_bytes
	}
	json_field(j, "totalSnapshots", i64(len(snapshots)))
	json_field(j, "storeBytes", store_size(call.store))
	// What the same files would take as plain copies.
	json_field(j, "fileBytes", file_bytes)
	if len(snapshots) > 0 {
		json_field(j, "oldestSnapshot", oldest)
		json_field(j, "newestSnapshot", newest)
	}
	return nil
}
