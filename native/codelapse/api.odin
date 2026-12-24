package codelapse

import "core:fmt"
import "core:mem/virtual"
import "core:os"
import "core:slice"
import "core:strings"
import "core:time"

// The same work as the commands, asked for with JSON: once ("api"), as a list
// ("batch"), or line by line for as long as the caller wants ("serve", which
// the extension uses). A table says which command answers a method and where
// its arguments and options are in the data.

Api_Field :: struct {
	// Where to look, first match first: "id|options.id".
	from:   string,
	// An option of the command, or "#0" for its first argument.
	to:     string,
	needed: bool,
}

Api_Method :: struct {
	name:    string,
	// Empty when run does it, or when the extension does.
	command: string,
	run:     proc(call: ^Call) -> Error,
	// The one part of the answer to give back, or empty for all of it.
	pick:    string,
	fields:  []Api_Field,
}

@(private = "file")
SNAPSHOT_ID :: Api_Field{"id|snapshotId", "#0", true}
@(private = "file")
RULE_ID :: Api_Field{"ruleId|id|pattern", "#0", true}

@(private = "file")
FILTER_FIELDS := []Api_Field {
	{"filter.tags|filter.tag|tags|tag", "tags", false},
	{"filter.favorites|filter.favorite|filter.isFavorite|favorites|favorite|isFavorite", "favorites", false},
	{"filter.dateRange.from|filter.dateRange.start|filter.startDate|filter.since|dateRange.from|dateRange.start|startDate|since", "since", false},
	{"filter.dateRange.to|filter.dateRange.end|filter.endDate|filter.until|dateRange.to|dateRange.end|endDate|until", "until", false},
	{"filter.searchText|filter.search|searchText|search", "search", false},
	{"filter.files|filter.filePath|filter.file|files|filePath|file", "files", false},
	{"filter.gitBranch|filter.branch|gitBranch|branch", "branch", false},
	{"filter.limit|limit", "limit", false},
	{"filter.offset|offset", "offset", false},
}

@(private = "file")
METHODS := []Api_Method {
	{"addAutoSnapshotRule", "rules add", nil, "", {
		{"rule.pattern|pattern", "#0", true},
		{"rule.intervalMinutes|intervalMinutes|rule.interval|interval", "#1", true},
		{"rule.description|description", "description", false},
		{"rule.tags|tags", "tags", false},
		{"rule.enabled|enabled", "enabled", false},
	}},
	{"analyzeChunk", "", nil, "", nil},
	{"analyzeFile", "", nil, "", nil},
	{"analyzeQuality", "", nil, "", nil},
	{"autoSnapshotBeforeGitOperation", "git auto-commit", nil, "", {
		{"operation", "#0", true},
		{"description", "description", false},
		{"includeUntracked", "include-untracked", false},
	}},
	{"batchAnalyze", "", nil, "", nil},
	{"batchSearch", "", nil, "", nil},
	{"chunkSnapshot", "", nil, "", nil},
	{"clearLogs", "diagnostics clear-logs", nil, "", {{"olderThan", "older-than", false}, {"level", "level", false}}},
	{"compareSnapshotFile", "files compare", nil, "", {
		{"snapshotId1|id1", "#0", true},
		{"snapshotId2|id2", "#1", true},
		{"filePath", "#2", true},
		{"contextLines|options.contextLines", "context", false},
		{"ignoreWhitespace|options.ignoreWhitespace", "ignore-whitespace", false},
	}},
	{"compareSnapshots", "snapshot compare", nil, "comparison", {{"snapshotId1|id1", "#0", true}, {"snapshotId2|id2", "#1", true}}},
	{"compareSnapshotWithGitCommit", "git compare", nil, "", {
		{"snapshotId|id", "#0", true},
		{"commitHash", "#1", true},
		{"includeFileList", "files", false},
	}},
	{"createBranch", "git branch", nil, "", {{"name", "#0", true}, {"checkout", "checkout", false}}},
	{"createGitCommitFromSnapshot", "git commit", nil, "", {
		{"snapshotId|id", "#0", true},
		{"commitMessage", "message", false},
		{"createBranch", "branch", false},
		{"includeUntracked", "include-untracked", false},
	}},
	{"deleteBranch", "git delete-branch", nil, "", {{"name", "#0", true}, {"force", "force", false}}},
	{"deleteSnapshot", "snapshot delete", nil, "", {SNAPSHOT_ID}},
	{"editSnapshotNotes", "filter edit-notes", nil, "", {SNAPSHOT_ID, {"notes", "#1", false}}},
	{"editSnapshotTags", "filter edit-tags", nil, "", {SNAPSHOT_ID, {"tags", "tags", false}}},
	{"editTaskReference", "filter edit-task", nil, "", {SNAPSHOT_ID, {"taskReference", "#1", false}}},
	{"enhancedChunkFile", "", nil, "", nil},
	{"enhancedSearch", "", nil, "", nil},
	{"exportConfig", "config export", nil, "", {{"filePath", "#0", true}, {"format", "format", false}}},
	{"exportSnapshot", "utility export", nil, "export", {SNAPSHOT_ID, {"format", "format", false}, {"outputPath", "output", false}}},
	{"exportSnapshotFile", "files export", nil, "", {
		{"snapshotId|id", "#0", true},
		{"filePath", "#1", true},
		{"outputPath", "#2", true},
		{"format", "format", false},
		{"includeMetadata", "metadata", false},
	}},
	{"filterSnapshots", "", run_filter, "", FILTER_FIELDS},
	{"getAutoSnapshotRules", "rules list", nil, "", nil},
	{"getChunkContext", "", nil, "", nil},
	{"getChunkDependencies", "", nil, "", nil},
	{"getChunkMetadata", "", nil, "", nil},
	{"getConfig", "config get", nil, "", {{"key", "#0", false}}},
	{"getConfigSchema", "config list", nil, "", nil},
	{"getCurrentState", "", nil, "", nil},
	{"getFileHistory", "files history", nil, "", {
		{"filePath", "#0", true},
		{"limit", "limit", false},
		{"since", "since", false},
		{"includeContent", "content", false},
		{"sortOrder", "sort-order", false},
	}},
	{"getGitBranchInfo", "git info", nil, "", nil},
	{"getLogs", "diagnostics logs", nil, "", {{"lines", "lines", false}, {"level", "level", false}, {"since", "since", false}}},
	{"getPerformanceMetrics", "diagnostics performance", nil, "", {{"includeHistory", "history", false}, {"timeRange", "time-range", false}}},
	{"getSnapshot", "snapshot show", nil, "snapshot", {SNAPSHOT_ID}},
	{"getSnapshotChanges", "", run_changes, "changes", {SNAPSHOT_ID}},
	{"getSnapshotFile", "files show", nil, "", {
		{"snapshotId|id", "#0", true},
		{"filePath", "#1", true},
		{"includeContent", "content", false},
	}},
	{"getSnapshotFileContent", "", run_file_text, "content", {{"snapshotId|id", "#0", true}, {"filePath", "#1", true}}},
	{"getSnapshots", "snapshot list", nil, "snapshots", {
		{"filter.tags|filter.tag|tags|tag", "tags", false},
		{"filter.favorites|filter.favorite|filter.isFavorite|favorites|favorite|isFavorite", "favorites", false},
		{"filter.dateRange.start|filter.dateRange.from|filter.startDate|filter.since|dateRange.start|dateRange.from|startDate|since", "since", false},
		{"filter.dateRange.end|filter.dateRange.to|filter.endDate|filter.until|dateRange.end|dateRange.to|endDate|until", "until", false},
		{"filter.search|filter.searchText|search|searchText", "search", false},
		{"filter.filePath|filter.file|filePath|file", "file", false},
		{"filter.limit|limit", "limit", false},
	}},
	{"getStatus", "status", nil, "", nil},
	{"getStoreStats", "store stats", nil, "", nil},
	{"getSystemInfo", "diagnostics system", nil, "", nil},
	{"getWorkspaceInfo", "workspace info", nil, "workspace", nil},
	{"healthCheck", "diagnostics health", nil, "", nil},
	{"importConfig", "config import", nil, "", {{"filePath", "#0", true}, {"merge", "merge", false}}},
	{"indexSnapshots", "", nil, "", nil},
	{"listBranches", "git branches", nil, "", nil},
	{"listChunks", "", nil, "", nil},
	{"listSnapshotFiles", "files list", nil, "", {
		{"snapshotId|id", "#0", true},
		{"changedOnly", "changed-only", false},
		{"includeContent", "content", false},
		{"pattern", "pattern", false},
		{"sortBy", "sort-by", false},
		{"sortOrder", "sort-order", false},
	}},
	{"navigateSnapshot", "snapshot navigate", nil, "navigation", {{"direction", "#0", true}}},
	{"previewRestore", "", run_preview, "", {SNAPSHOT_ID, {"selectedFiles|files", "files", false}}},
	{"removeAutoSnapshotRule", "rules remove", nil, "", {RULE_ID}},
	{"resetConfig", "config reset", nil, "", {{"key", "#0", false}}},
	{"restoreSnapshot", "snapshot restore", nil, "", {
		SNAPSHOT_ID,
		{"options.backup|options.createBackupSnapshot|backup|createBackupSnapshot", "backup", false},
		{"options.selectedFiles|options.files|selectedFiles|files", "files", false},
	}},
	{"restoreSnapshotFile", "files restore", nil, "", {
		{"snapshotId|id", "#0", true},
		{"filePath", "#1", true},
		{"targetPath", "to", false},
		{"createBackup", "backup", false},
	}},
	{"runDiagnostics", "diagnostics run", nil, "", {
		{"includeSystemInfo", "system", false},
		{"checkSnapshots", "snapshots", false},
		{"checkGit", "git", false},
		{"checkConfiguration", "config", false},
	}},
	{"searchSnapshots", "", nil, "", nil},
	{"setConfig", "config set", nil, "", {{"key", "#0", true}, {"value", "#1", true}}},
	{"streamLogs", "", run_stream_logs, "", nil},
	{"switchBranch", "git checkout", nil, "", {{"name", "#0", true}}},
	{"takeSnapshot", "snapshot create", nil, "", {
		{"description", "#0", false},
		{"tags", "tags", false},
		{"notes", "notes", false},
		{"taskReference", "task-ref", false},
		{"isFavorite", "favorite", false},
		{"isSelective", "selective", false},
		{"selectedFiles", "files", false},
		{"skipUnchanged", "if-changed", false},
	}},
	{"testAutoSnapshotRule", "rules test", nil, "", {
		{"pattern", "#0", true},
		{"samplePaths", "paths", false},
		{"testPath|path", "path", false},
	}},
	{"toggleAutoSnapshotRule", "rules toggle", nil, "", {RULE_ID, {"enabled", "enabled", false}}},
	{"toggleFavoriteStatus", "filter favorite", nil, "", {SNAPSHOT_ID, {"isFavorite", "favorite", false}}},
	{"updateAutoSnapshotRule", "rules update", nil, "", {
		RULE_ID,
		{"updates.pattern|pattern", "pattern", false},
		{"updates.intervalMinutes|intervalMinutes", "interval", false},
		{"updates.description|description", "description", false},
		{"updates.tags|tags", "tags", false},
		{"updates.enabled|enabled", "enabled", false},
	}},
	{"updateSnapshotMetadata", "snapshot edit", nil, "", {
		SNAPSHOT_ID,
		{"updates.description|metadata.description|description", "description", false},
		{"updates.tags|metadata.tags|tags", "tags", false},
		{"updates.notes|metadata.notes|notes", "notes", false},
		{"updates.taskReference|metadata.taskReference|taskReference", "task-ref", false},
		{"updates.isFavorite|metadata.isFavorite|isFavorite", "favorite", false},
	}},
	{"validateConfig", "config validate", nil, "", nil},
	{"validateSnapshot", "utility validate", nil, "validation", {SNAPSHOT_ID}},
}

@(private = "file")
find_method :: proc(name: string) -> (method: ^Api_Method, err: Error) {
	for &own in METHODS {
		if own.name == name {
			return &own, nil
		}
	}
	if name == "" {
		return nil, "API method must be a non-empty string"
	}
	return nil, errorf("API method \"%s\" is not allowed. Use \"codelapse config list\" or documentation to find supported API methods.", name)
}

// What a command line would have as text.
@(private = "file")
as_text :: proc(value: Json_Value) -> string {
	if value.kind == .Text || value.kind == .Number {
		return value.text
	}
	j: Json
	json_plain(&j, value)
	return strings.to_string(j.out)
}

@(private = "file")
fill_call :: proc(call: ^Call, method: ^Api_Method, data: Json_Value) -> Error {
	args := strings.fields(call.command.args)
	for field in method.fields {
		value: Json_Value
		found: bool
		if data.kind == .Object {
			alternatives := field.from
			for path in strings.split_iterator(&alternatives, "|") {
				value, found = get_path(data, path)
				if found && value.kind != .Null {
					break
				}
				found = false
			}
		} else if field.to == "#0" {
			// A few methods also take the bare id.
			value, found = data, true
		}
		if strings.has_prefix(field.to, "#") {
			if field.needed && (!found || (value.kind == .Text && strings.trim_space(value.text) == "" && call.command.name != "config set")) {
				name := field.from
				if bar := strings.index_byte(name, '|'); bar >= 0 {
					name = name[:bar]
				}
				return errorf("Missing or invalid \"%s\": expected a non-empty string.", name[strings.last_index_byte(name, '.') + 1:])
			}
			// The rest of the arguments stay in their places.
			if found || int(field.to[1] - '0') >= len(args) || strings.has_prefix(args[field.to[1] - '0'], "<") {
				append(&call.args, as_text(value) if found else "")
			}
			continue
		}
		if !found {
			continue
		}
		#partial switch value.kind {
		case .True:
			call.flags[field.to] = ""
		case .False:
			call.flags[strings.concatenate({"no-", field.to})] = ""
		case .List:
			// No files means all of them, as before, except when that would
			// overwrite the workspace: the restore asks for a choice then.
			if len(value.items) == 0 && field.to == "files" && call.command.run != run_restore && call.command.run != run_preview {
				continue
			}
			items := make([]string, len(value.items))
			for item, i in value.items {
				if item.kind != .Text {
					return errorf("Invalid \"%s\": expected a list of texts.", field.to)
				}
				items[i] = item.text
			}
			call.lists[field.to] = items
			// So that it also counts as given.
			call.flags[field.to] = strings.join(items, ",")
		case:
			call.flags[field.to] = as_text(value)
		}
	}
	for len(call.args) < len(args) && strings.has_prefix(args[len(call.args)], "<") {
		append(&call.args, "")
	}
	return nil
}

// Does one thing. The result is JSON. failed: it was tried, and the result
// tells what went wrong.
call_method :: proc(parent: ^Call, name: string, data: Json_Value) -> (result: string, failed: bool, err: Error) {
	method := find_method(name) or_return
	if method.command == "" && method.run == nil {
		answer, _ := ask_extension(parent, name, data) or_return
		success, _ := json_get(answer, "success")
		return as_json(answer), success.kind == .False, nil
	}
	call := new(Call)
	call.folder = parent.folder
	call.workspace = parent.workspace
	call.from_api = true
	if method.run != nil {
		call.command = new(Command)
		call.command.name = name
		call.command.run = method.run
	} else {
		call.command = find_command(strings.fields(method.command))
	}
	fill_call(call, method, data) or_return
	read_config(call) or_return
	execute(call) or_return
	if method.pick == "" {
		return strings.to_string(call.reply.out), call.failed, nil
	}
	return json_picked(&call.reply, method.pick) or_else "null", call.failed, nil
}

@(private = "file")
as_json :: proc(value: Json_Value) -> string {
	j: Json
	json_plain(&j, value)
	return strings.to_string(j.out)
}

// ---- Methods without a command ----

@(private = "file")
run_changes :: proc(call: ^Call) -> Error {
	open(call, .Read) or_return
	snapshot := find_snapshot(call.store, call.args[0]) or_return
	json_changes(&call.reply, call.store, snapshot) or_return
	return nil
}

@(private = "file")
run_file_text :: proc(call: ^Call) -> Error {
	open(call, .Read) or_return
	snapshot := find_snapshot(call.store, call.args[0]) or_return
	path, inside := workspace_path(call.workspace, call.args[1])
	entry, found := find_entry(call.store, snapshot.root, path)
	if inside && found && entry.kind != .Dir {
		data := get_object(call.store, entry.hash) or_return
		if is_text(data) {
			json_field(&call.reply, "content", string(data))
			return nil
		}
	}
	// Not there, or not text; getSnapshotFile can return any file.
	json_null(&call.reply, "content")
	return nil
}

@(private = "file")
run_preview :: proc(call: ^Call) -> Error {
	call.flags["dry-run"] = ""
	return run_restore(call)
}

@(private = "file")
run_stream_logs :: proc(call: ^Call) -> Error {
	return "One answer cannot hold a stream. Use \"codelapse diagnostics logs --follow\"."
}

// ---- Commands ----

run_api :: proc(call: ^Call) -> Error {
	data := Json_Value {
		kind = .Object,
	}
	if text, given := call.flags["data"]; given && text != "" {
		parsed, err := json_parse(text)
		if err != nil {
			return errorf("What --data gives is %s", err.(string))
		}
		data = parsed
	}
	result, _ := call_method(call, call.args[0], data) or_return
	json_raw(&call.reply, "result", result)
	return nil
}

BATCH_SHAPE :: `Batch file must contain an array of command objects, either as a top-level array [{ "method": "name", "data": { ... } }] or wrapped as { "commands": [{ "method": "name", "data": { ... } }] }`

@(private = "file")
failure_text :: proc(result: Json_Value) -> string {
	reason, _ := json_get(result, "error")
	text := reason.text if reason.kind == .Text else json_get_text(reason, "message")
	if text != "" {
		return text
	}
	failed := json_get(result, "failedOperations") or_else (json_get(result, "failedQueries") or_else Json_Value{})
	total := json_get(result, "totalOperations") or_else (json_get(result, "totalQueries") or_else Json_Value{})
	if failed.kind == .Number && total.kind == .Number {
		return fmt.aprintf("%s of %s item(s) failed", failed.text, total.text)
	}
	return "command failed"
}

run_batch :: proc(call: ^Call) -> Error {
	commands := read_json_file(call, call.args[0]) or_return
	if commands.kind == .Object {
		commands, _ = json_get(commands, "commands")
	}
	if commands.kind != .List {
		return BATCH_SHAPE
	}
	// Nothing runs when one of them cannot.
	for command, i in commands.items {
		if command.kind != .Object {
			return errorf("Batch command at index %d must be an object", i)
		}
		method := json_get_text(command, "method")
		if strings.trim_space(method) == "" {
			return errorf("Batch command at index %d must include a non-empty \"method\" string", i)
		}
		find_method(method) or_return
		if data, given := json_get(command, "data"); given && data.kind != .Object {
			return errorf("Batch command at index %d has invalid \"data\": expected an object", i)
		}
	}
	results: Json
	json_begin(&results, '[')
	failures := 0
	for command in commands.items {
		method := json_get_text(command, "method")
		data, given := json_get(command, "data")
		result, failed, err := call_method(call, method, data if given else {kind = .Object})
		json_begin(&results, '{')
		json_begin(&results, '{', "command")
		json_field(&results, "method", method)
		if given {
			json_value(&results, "data", data)
		}
		json_end(&results, '}')
		json_field(&results, "success", err == nil && !failed)
		if err != nil {
			json_field(&results, "error", err.(string))
		} else {
			json_raw(&results, "result", result)
			if failed {
				answer := json_parse(result) or_return
				json_field(&results, "error", failure_text(answer))
			}
		}
		json_end(&results, '}')
		failures += int(err != nil || failed)
	}
	json_end(&results, ']')
	call.failed = failures > 0
	json_field(&call.reply, "total", i64(len(commands.items)))
	json_field(&call.reply, "failed", i64(failures))
	json_raw(&call.reply, "results", strings.to_string(results.out))
	return nil
}

// Answers until its input ends. Each request has its own memory, all of which
// is given back afterwards, so this can run for days.
run_serve :: proc(call: ^Call) -> Error {
	call.printed = true
	survive_closed_pipes()
	if folder, given := call.flags["workspace"]; given {
		when ODIN_OS == .Windows {
			folder, _ = strings.replace_all(folder, "\\", "/")
		}
		folder = strings.trim_right(folder, "/")
		stat, err := fs_stat(folder)
		if !is_full_path(folder) || err != .None || stat.kind != .Dir || strings.has_suffix(folder, ":") {
			return errorf("%s cannot be the workspace. Give the full path of a folder.", call.flags["workspace"])
		}
		call.workspace, call.folder = folder, folder
	}
	if text, given := call.flags["settings"]; given {
		settings, err := json_parse(text)
		if err != nil || settings.kind != .Object {
			return "What --settings gives is not a JSON object"
		}
		if problems := check_settings(settings); len(problems) > 0 {
			return problems[0]
		}
		options.settings = settings
	}
	received: [dynamic]u8
	arena: virtual.Arena
	if err := virtual.arena_init_growing(&arena); err != nil {
		return "Not enough memory"
	}
	buffer := make([]u8, 64 * 1024)
	seen := 0
	ended := false
	for {
		end := strings.index_byte(string(received[seen:]), '\n')
		if end < 0 {
			seen = len(received)
			n, _ := os.read(os.stdin, buffer)
			if n > 0 {
				append(&received, ..buffer[:n])
				continue
			}
			if ended || len(received) == 0 {
				return nil
			}
			// The last line may lack its end.
			ended = true
			append(&received, '\n')
			continue
		}
		line := string(received[:seen + end])
		ok := true
		if strings.trim_space(line) != "" {
			context.allocator = virtual.arena_allocator(&arena)
			ok = print_out(answer_line(call, line))
		}
		virtual.arena_free_all(&arena)
		free_all(context.temp_allocator)
		remove_range(&received, 0, seen + end + 1)
		seen = 0
		if !ok {
			return nil
		}
	}
}

@(private = "file")
answer_line :: proc(call: ^Call, line: string) -> string {
	j: Json
	json_begin(&j, '{')
	request, err := json_parse(line)
	id, _ := json_get(request, "id")
	json_value(&j, "id", id)
	result: string
	if err != nil {
		err = errorf("The request is %s", err.(string))
	} else {
		data, given := json_get(request, "data")
		result, _, err = call_method(call, json_get_text(request, "method"), data if given && data.kind != .Null else {kind = .Object})
	}
	json_field(&j, "success", err == nil)
	if err != nil {
		json_field(&j, "error", err.(string))
	} else {
		json_raw(&j, "result", result)
	}
	json_end(&j, '}')
	return strings.to_string(j.out)
}

// ---- Watching ----

@(private = "file")
Seen :: struct {
	changed: map[string]i64,
	current: string,
}

// The lock is not taken: a watcher must never hold up anybody else. Records
// only ever appear, change and disappear whole.
@(private = "file")
look_at_store :: proc(dir: string) -> (seen: Seen) {
	entries, _ := fs_list(join_path(dir, "snapshots"))
	for entry in entries {
		if strings.has_suffix(entry.name, ".json") {
			seen.changed[strings.trim_suffix(entry.name, ".json")] = entry.stat.mtime
		}
	}
	data, _, _ := fs_read(join_path(dir, "current"))
	if value, err := json_parse(string(data)); err == nil {
		seen.current = json_get_text(value, "id")
	}
	return
}

run_watch :: proc(call: ^Call) -> Error {
	WAIT :: 250 * time.Millisecond
	for name in split_list(call.flags["events"]) {
		if name != "snapshots" {
			return errorf("Cannot watch \"%s\". Only \"snapshots\" can be watched.", name)
		}
	}
	call.printed = true
	survive_closed_pipes()
	dir := join_path(join_path(call.workspace, call.config.location), "store")
	arenas: [2]virtual.Arena
	for &arena in arenas {
		if err := virtual.arena_init_growing(&arena); err != nil {
			return "Not enough memory"
		}
	}
	now := 0
	before: Seen
	{
		context.allocator = virtual.arena_allocator(&arenas[0])
		before = look_at_store(dir)
	}
	for {
		time.sleep(WAIT)
		now = 1 - now
		virtual.arena_free_all(&arenas[now])
		context.allocator = virtual.arena_allocator(&arenas[now])
		after := look_at_store(dir)
		created, deleted, edited: [dynamic]string
		for id, changed in after.changed {
			if old, known := before.changed[id]; !known {
				append(&created, id)
			} else if old != changed {
				append(&edited, id)
			}
		}
		for id in before.changed {
			if id not_in after.changed {
				append(&deleted, id)
			}
		}
		if len(created) + len(deleted) + len(edited) > 0 || before.current != after.current {
			slice.sort(created[:])
			slice.sort(deleted[:])
			slice.sort(edited[:])
			j: Json
			json_begin(&j, '{')
			json_field(&j, "type", "event")
			json_begin(&j, '{', "event")
			json_field(&j, "type", "snapshots")
			json_begin(&j, '{', "data")
			json_field(&j, "created", created[:])
			json_field(&j, "deleted", deleted[:])
			json_field(&j, "edited", edited[:])
			if after.current != "" {
				json_field(&j, "current", after.current)
			} else {
				json_null(&j, "current")
			}
			json_end(&j, '}')
			json_end(&j, '}')
			json_end(&j, '}')
			if !print_out(strings.to_string(j.out)) {
				return nil
			}
		}
		before = after
		free_all(context.temp_allocator)
	}
}
