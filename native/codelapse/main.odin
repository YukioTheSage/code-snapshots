package codelapse

import "core:fmt"
import "core:os"
import "core:slice"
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
	// Settings that win over all others.
	settings:   Json_Value,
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
	// For the commands the extension answers.
	ask:         ^Ask,
	// Printed when it fails.
	suggestions: []string,
}

// One parsed command line. The answer is written to `reply`, which already
// holds the opening of the JSON object.
Call :: struct {
	command:   ^Command,
	args:      [dynamic]string,
	flags:     map[string]string,
	// Where the command was run.
	folder:    string,
	workspace: string,
	config:    Config,
	// Why the settings cannot be used, for the commands that report on them.
	config_error: Error,
	store:     ^Store,
	reply:     Json,
	// The command ran, but part of what it was asked did not work.
	failed:    bool,
	// The command has printed its answer itself.
	printed:   bool,
	from_api:  bool,
	suggestions: []string,
	// Lists given through the API, where a name may hold a comma.
	lists:     map[string][]string,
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

MAIN_COMMANDS := []Command {
	{"status", "", "", "Show the workspace and its snapshots", {}, run_status, nil, nil},
	{"api", "", "<method>", "Call one method of the API with JSON", {
		{"data", "d", "json", "What to give the method"},
	}, run_api, nil, nil},
	{"batch", "", "<file>", "Run a list of API calls from a JSON file", {}, run_batch, nil, nil},
	{"serve", "", "", "Answer API calls on standard input, one JSON object a line", {
		{"workspace", "", "folder", "Use exactly this folder"},
		{"settings", "", "json", "Settings that win over all others"},
	}, run_serve, nil, nil},
	{"watch", "", "", "Print a line whenever snapshots are added or removed", {
		{"events", "", "events", "Only \"snapshots\" at the moment"},
	}, run_watch, nil, nil},
}

SNAPSHOT_COMMANDS := []Command {
	{"snapshot create", "new", "[description]", "Create a new snapshot", {
		{"tags", "t", "tags", "Comma-separated tags"},
		{"notes", "n", "notes", "Snapshot notes"},
		{"task-ref", "r", "ref", "Task reference"},
		{"favorite", "f", "", "Mark as favorite"},
		{"selective", "s", "", "Save only the files named with --files"},
		{"files", "", "files", "Comma-separated files or folders"},
		{"if-changed", "", "", "Do nothing when the last snapshot already has all of it"},
	}, run_create, nil, nil},
	{"snapshot list", "ls", "", "List all snapshots", {
		{"tags", "t", "tags", "Only snapshots with all these tags"},
		{"favorites", "f", "", "Only favorites"},
		{"limit", "l", "number", "Show at most this many, newest kept"},
		{"since", "", "date", "Only since a date (2026-01-31, today, 1h, 2d, 1w)"},
		{"until", "", "date", "Only up to a date"},
		{"search", "", "text", "Only with this in the description, notes or tags"},
		{"file", "", "file", "Only snapshots that hold this file or folder"},
	}, run_list, nil, nil},
	{"snapshot show", "", "<id>", "Show a snapshot and its files", {
		{"files", "", "", "Also list what changed since the snapshot before it"},
		{"content", "", "file", "Also show one file"},
	}, run_show, nil, nil},
	{"snapshot restore", "", "<id>", "Restore a snapshot", {
		{"backup", "", "", "Always take a backup snapshot first"},
		{"files", "", "files", "Only these comma-separated files or folders"},
		{"dry-run", "", "", "Only show what would change"},
		{"yes", "y", "", "Accepted for older scripts; there is no question to skip"},
	}, run_restore, nil, nil},
	{"snapshot delete", "rm", "<id>", "Delete a snapshot", {
		{"yes", "y", "", "Accepted for older scripts; there is no question to skip"},
		{"force", "", "", "Accepted for older scripts; snapshots no longer depend on each other"},
	}, run_delete, nil, nil},
	{"snapshot compare", "diff", "<id1> <id2>", "Compare two snapshots", {
		{"files", "", "", "Leave out the line-by-line differences"},
	}, run_compare, nil, nil},
	{"snapshot navigate", "nav", "<direction>", "Move to the previous or next snapshot, without changing files", {}, run_navigate, nil, nil},
	{"snapshot edit", "", "<id>", "Change a snapshot's description, tags or notes", EDIT_OPTIONS, run_edit, nil, nil},
}

STORE_COMMANDS := []Command {
	{"store stats", "", "", "Show how many snapshots there are and the space they use", {}, run_stats, nil, nil},
	{"store verify", "", "", "Check every stored byte", {}, run_verify, nil, nil},
	{"store cleanup", "", "", "Free space no snapshot uses", {}, run_cleanup, nil, nil},
}

Group :: struct {
	name:        string,
	alias:       string,
	description: string,
	commands:    []Command,
}

GROUPS := []Group {
	{"", "", "", MAIN_COMMANDS},
	{"snapshot", "snap", "Save, restore, compare and manage snapshots", SNAPSHOT_COMMANDS},
	{"files", "", "Look at, compare, restore and export single files", FILE_COMMANDS},
	{"filter", "f", "Find snapshots and edit their details", FILTER_COMMANDS},
	{"git", "g", "Work with git", GIT_COMMANDS},
	{"rules", "r", "Rules for automatic snapshots", RULE_COMMANDS},
	{"config", "cfg", "Settings", CONFIG_COMMANDS},
	{"workspace", "ws", "The workspace and what is open in the editor", WORKSPACE_COMMANDS},
	{"utility", "util", "Check or export a snapshot", UTILITY_COMMANDS},
	{"diagnostics", "diag", "Health checks and logs", DIAGNOSTICS_COMMANDS},
	{"store", "", "The folder all snapshots are kept in", STORE_COMMANDS},
	{"search", "", "Search in snapshots (needs VS Code)", SEARCH_COMMANDS},
	{"search-enhanced", "se", "Search in snapshots, with more detail (needs VS Code)", ENHANCED_SEARCH_COMMANDS},
	{"analyze", "an", "Analyse code (needs VS Code)", ANALYZE_COMMANDS},
	{"chunk", "ch", "Split code into parts (needs VS Code)", CHUNK_COMMANDS},
}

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
	err := prepare(call)
	if err == nil {
		err = execute(call)
	}
	if options.verbose {
		warn("%s took %.1f ms", call.command.name, time.duration_milliseconds(time.tick_since(started)))
	}
	if err != nil {
		suggestions := call.suggestions if call.suggestions != nil else call.command.suggestions
		call.reply = {}
		json_begin(&call.reply, '{')
		json_field(&call.reply, "success", false)
		json_field(&call.reply, "error", err.(string))
		if len(suggestions) > 0 {
			json_field(&call.reply, "suggestions", suggestions)
		}
		json_end(&call.reply, '}')
	}
	if !options.silent && !(call.printed && err == nil) && !print_out(strings.to_string(call.reply.out)) {
		return 1
	}
	return 0 if err == nil && !call.failed else 1
}

REPLY_START :: `{"success":true`

// Runs the command and leaves its whole answer in call.reply.
execute :: proc(call: ^Call) -> Error {
	json_begin(&call.reply, '{')
	json_field(&call.reply, "success", true)
	defer close_store(call.store)
	call.command.run(call) or_return
	json_end(&call.reply, '}')
	if call.failed {
		text := strings.to_string(call.reply.out)
		call.reply.out = strings.builder_make()
		strings.write_string(&call.reply.out, `{"success":false`)
		strings.write_string(&call.reply.out, text[len(REPLY_START):])
	}
	return nil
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
		if len(words) == 0 && arg == "help" {
			print_help(args[i + 1:], find_command(args[i + 1:]) if i + 1 < len(args) else nil)
			return nil, true, true
		}
		append(&words, arg)
		call.command = find_command(words[:])
		if call.command == nil && (len(words) == 2 || find_group(words[0]) == nil) {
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
	name, group := words[0], ""
	if len(words) >= 2 {
		found := find_group(words[0])
		if found == nil {
			return nil
		}
		name, group = words[1], found.name
	}
	for own in GROUPS {
		if own.name != group {
			continue
		}
		for &command in own.commands {
			if command.name[strings.index_byte(command.name, ' ') + 1:] == name || (command.alias != "" && command.alias == name) {
				return &command
			}
		}
	}
	return nil
}

find_group :: proc(word: string) -> ^Group {
	for &group in GROUPS {
		if group.name != "" && (group.name == word || group.alias == word) {
			return &group
		}
	}
	return nil
}

find_option :: proc(command: ^Command, given: string) -> (Option, bool) {
	matches :: proc(option: Option, given: string) -> bool {
		if strings.has_prefix(given, "--") {
			return given[2:] == option.name
		}
		return option.short != "" && given[1:] == option.short
	}
	if command != nil {
		for option in options_of(command) {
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
		if own := options_of(only); len(own) > 0 {
			fmt.sbprintf(&out, "\nOptions:\n")
			write_options(&out, own)
		}
	} else {
		group := find_group(words[0]) if len(words) > 0 else &GROUPS[0]
		if group == nil {
			group = &GROUPS[0]
		}
		fmt.sbprintf(&out, "Usage: codelapse %s<command> [options]\n\nCommands:\n", strings.concatenate({group.name, " "}) if group.name != "" else "")
		for command in group.commands {
			fmt.sbprintf(&out, "  %-36s %s\n", strings.trim_space(strings.concatenate({command.name, " ", command.args})), command.description)
		}
		if group.name == "" {
			fmt.sbprintf(&out, "\nGroups, each with its own --help:\n")
			for other in GROUPS[1:] {
				names := other.name if other.alias == "" else fmt.aprintf("%s, %s", other.name, other.alias)
				fmt.sbprintf(&out, "  %-36s %s\n", names, other.description)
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
	call.folder = cwd
	call.workspace = find_workspace(cwd)
	return read_config(call)
}

read_config :: proc(call: ^Call) -> Error {
	name := call.command.name
	if strings.has_prefix(name, "config ") || name == "api" || name == "batch" || name == "serve" {
		return nil
	}
	call.config, call.config_error = load_config(call.workspace)
	if strings.has_prefix(name, "diagnostics ") {
		// These report what is wrong.
		if call.config.location == "" {
			call.config.location = ".snapshots"
		}
		return nil
	}
	return call.config_error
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

// A list from the command line or the API.
list_flag :: proc(call: ^Call, name: string) -> []string {
	return call.lists[name] or_else split_list(call.flags[name])
}

// How many, or 0 when nothing was said.
number_flag :: proc(call: ^Call, name: string, least := 1) -> (number: int, err: Error) {
	text, given := call.flags[name]
	if !given {
		return
	}
	ok: bool
	number, ok = strconv.parse_int(text, 10)
	if !ok || number < least {
		return 0, errorf("Invalid %s %q. Use a number of at least %d.", name, text, least)
	}
	return
}

chosen_files :: proc(call: ^Call) -> (files: []string, err: Error) {
	list := list_flag(call, "files")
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
		tags = list_flag(call, "tags"),
		notes = call.flags["notes"],
		task_reference = call.flags["task-ref"],
		is_favorite = "favorite" in call.flags,
		is_selective = "selective" in call.flags || "files" in call.flags,
		selected_files = files,
		if_changed = "if-changed" in call.flags,
	}) or_return
	if snapshot.id == "" {
		json_null(&call.reply, "snapshot")
		json_field(&call.reply, "message", "Nothing changed since the last snapshot")
		return nil
	}
	json_snapshot(&call.reply, "snapshot", snapshot)
	json_field(&call.reply, "message", fmt.aprintf("Snapshot \"%s\" created successfully", description))
	json_skipped(&call.reply, snapshot.skipped)
	return nil
}

run_list :: proc(call: ^Call) -> Error {
	since := parse_date(call.flags["since"]) or_return if "since" in call.flags else 0
	until := parse_date(call.flags["until"], true) or_return if "until" in call.flags else max(i64)
	search := strings.to_lower(call.flags["search"])
	file := ""
	if typed, given := call.flags["file"]; given {
		ok: bool
		file, ok = workspace_path(call.workspace, typed)
		if !ok {
			return errorf("%s is not inside the workspace", typed)
		}
	}
	limit := number_flag(call, "limit") or_return
	tags := list_flag(call, "tags")
	open(call, .Read) or_return
	kept := matching_snapshots(call.store, {
		tags      = tags,
		favorites = "favorites" in call.flags,
		since     = since,
		until     = until,
		search    = search,
		files     = {file} if file != "" else nil,
	})
	first := max(0, len(kept) - limit) if limit > 0 else 0
	json_begin(&call.reply, '[', "snapshots")
	for snapshot in kept[first:] {
		json_snapshot(&call.reply, "", snapshot)
	}
	json_end(&call.reply, ']')
	json_field(&call.reply, "total", i64(len(kept) - first))
	return nil
}

Snapshot_Filter :: struct {
	tags:      []string,
	favorites: bool,
	since:     i64,
	until:     i64,
	// In lower case.
	search:    string,
	// One of these is enough.
	files:     []string,
	branch:    string,
}

matching_snapshots :: proc(store: ^Store, filter: Snapshot_Filter) -> []Snapshot {
	kept := make([dynamic]Snapshot)
	outer: for snapshot in store.snapshots {
		if snapshot.timestamp < filter.since || snapshot.timestamp > filter.until || (filter.favorites && !snapshot.is_favorite) {
			continue
		}
		for tag in filter.tags {
			if !slice.contains(snapshot.tags, tag) {
				continue outer
			}
		}
		if (filter.search != "" && !mentions(snapshot, filter.search)) || (filter.branch != "" && snapshot.git_branch != filter.branch) {
			continue
		}
		holds := len(filter.files) == 0
		for file in filter.files {
			if !holds {
				_, holds = find_entry(store, snapshot.root, file)
			}
		}
		if holds {
			append(&kept, snapshot)
		}
	}
	return kept[:]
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

json_changes :: proc(j: ^Json, store: ^Store, snapshot: ^Snapshot) -> Error {
	json_comparison(j, changes_since_before(store, snapshot) or_return)
	return nil
}

json_comparison :: proc(j: ^Json, changes: Comparison) {
	json_begin(j, '{', "changes")
	json_field(j, "added", changes.added[:])
	json_field(j, "modified", changes.modified[:])
	json_field(j, "deleted", changes.deleted[:])
	json_end(j, '}')
}

run_show :: proc(call: ^Call) -> Error {
	open(call, .Read) or_return
	snapshot := find_snapshot(call.store, call.args[0]) or_return
	json_snapshot_with_files(&call.reply, "snapshot", call.store, snapshot^) or_return
	if "files" in call.flags {
		json_changes(&call.reply, call.store, snapshot) or_return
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
		dry_run = "dry-run" in call.flags,
	}) or_return
	if "dry-run" in call.flags {
		json_comparison(&call.reply, result.changes)
		json_skipped(&call.reply, result.skipped[:])
		return nil
	}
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
			snapshot.tags = list_flag(call, "tags")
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

run_verify :: proc(call: ^Call) -> Error {
	open(call, .Read) or_return
	problems := make([dynamic]string)
	append(&problems, ..call.store.damaged[:])
	for file in check_snapshots(call.store, call.store.snapshots[:]) {
		append(&problems, broken_text(file))
	}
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
