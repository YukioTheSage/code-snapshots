package codelapse

import "core:fmt"

DIAGNOSTICS_COMMANDS := []Command {
	{"diagnostics run", "", "", "Check the snapshots, the settings and git", {
		{"no-system", "", "", "Leave out what system this is"},
		{"no-snapshots", "", "", "Do not read the snapshots"},
		{"no-git", "", "", "Do not look at git"},
		{"no-config", "", "", "Do not check the settings"},
	}, run_diagnostics, nil, nil},
	{"diagnostics system", "", "", "Show the version, the system and the space used", {}, run_system, nil, nil},
	{"diagnostics health", "", "", "Give the state of everything as one score", {
		{"no-performance", "", "", "Accepted for older scripts"},
		{"no-connectivity", "", "", "Do not look at git"},
		{"no-storage", "", "", "Do not read the snapshots"},
	}, run_health, nil, nil},
	{"diagnostics performance", "", "", "Show timings, from VS Code", {
		{"no-history", "", "", "Leave out earlier timings"},
		{"time-range", "", "range", "1h, 6h or 1d"},
	}, run_performance, nil, nil},
	{"diagnostics logs", "", "", "Show the log of the extension", {
		{"lines", "l", "number", "How many (default 100)"},
		{"level", "", "level", "error, warn, info or debug"},
		{"since", "", "time", "Only since a time (1h, 2d)"},
		{"follow", "f", "", "Keep printing new lines"},
	}, run_logs, nil, nil},
	{"diagnostics clear-logs", "", "", "Empty the log of the extension", {
		{"older-than", "", "time", "Only lines older than this"},
		{"level", "", "level", "Only lines of this level"},
	}, run_clear_logs, nil, nil},
}

WORKSPACE_COMMANDS := []Command {
	{"workspace info", "", "", "Show the workspace folder and its settings", {}, run_workspace_info, nil, nil},
	{"workspace state", "", "", "Show what is open in the editor (needs VS Code)", {}, run_workspace_state, nil, nil},
	{"workspace files", "", "", "List open and unsaved files (needs VS Code)", {
		{"changed", "", "", "Only unsaved files"},
	}, run_workspace_files, nil, nil},
}

@(private = "file")
Check :: struct {
	name:   string,
	ok:     bool,
	detail: string,
}

@(private = "file")
Report :: struct {
	checks: [dynamic]Check,
	broken: [dynamic]Broken_File,
	time:   string,
}

@(private = "file")
make_report :: proc(call: ^Call, snapshots, git, config: bool) -> (report: Report) {
	add :: proc(report: ^Report, name: string, ok: bool, detail: string) {
		append(&report.checks, Check{name, ok, detail})
	}
	report.time = iso_date(now_ms())
	open_err := open(call, .Read)
	if snapshots {
		if open_err != nil {
			add(&report, "snapshot-store", false, open_err.(string))
		} else {
			store := call.store
			for problem in store.damaged {
				append(&report.broken, Broken_File{reason = problem})
			}
			append(&report.broken, ..check_snapshots(store, store.snapshots[:])[:])
			detail := "all snapshot content is complete and undamaged"
			if len(report.broken) > 0 {
				detail = fmt.aprintf("%d problem(s); the first is %s", len(report.broken), broken_text(report.broken[0]))
			}
			add(&report, "snapshot-integrity", len(report.broken) == 0, detail)
			add(&report, "snapshot-store", true, fmt.aprintf("%d snapshot(s), %d bytes", len(store.snapshots), store_size(store)))
		}
	}
	if config {
		add(&report, "config", call.config_error == nil, "configuration is valid" if call.config_error == nil else call.config_error.(string))
	}
	if git {
		branch, commit := read_git_head(call.workspace)
		detail := "not a git repository (informational)"
		if branch != "" || commit != "" {
			detail = fmt.aprintf("repository on branch %s", branch) if branch != "HEAD" else fmt.aprintf("repository on commit %s", commit)
		}
		add(&report, "git", true, detail)
	}
	add(&report, "workspace", true, shown_path(call.workspace))
	return
}

@(private = "file")
count_failed :: proc(report: Report) -> (failed: int) {
	for check in report.checks {
		failed += int(!check.ok)
	}
	return
}

@(private = "file")
json_checks :: proc(j: ^Json, report: Report) {
	json_field(j, "healthy", count_failed(report) == 0)
	json_begin(j, '[', "checks")
	for check in report.checks {
		json_begin(j, '{')
		json_field(j, "name", check.name)
		json_field(j, "ok", check.ok)
		json_field(j, "detail", check.detail)
		json_end(j, '}')
	}
	json_end(j, ']')
}

run_diagnostics :: proc(call: ^Call) -> Error {
	report := make_report(call, "no-snapshots" not_in call.flags, "no-git" not_in call.flags, "no-config" not_in call.flags)
	j := &call.reply
	json_field(j, "generatedAt", report.time)
	json_checks(j, report)
	json_begin(j, '{', "integrity")
	json_field(j, "unrecoverableFileCount", i64(len(report.broken)))
	by_snapshot: map[string][dynamic]string
	names: File_Map
	for file in report.broken {
		if file.snapshot != "" {
			list := by_snapshot[file.snapshot]
			append(&list, file.path if file.path != "" else file.reason)
			by_snapshot[file.snapshot] = list
			names[file.snapshot] = {}
		}
	}
	json_field(j, "brokenSnapshotIds", sorted_paths(names))
	json_begin(j, '{', "perSnapshot")
	for id in sorted_paths(names) {
		json_field(j, id, by_snapshot[id][:])
	}
	json_end(j, '}')
	json_end(j, '}')
	json_begin(j, '[', "diagnostics")
	for check in report.checks {
		json_begin(j, '{')
		json_field(j, "category", check.name)
		json_field(j, "level", "info" if check.ok else "error")
		json_field(j, "message", check.detail)
		json_begin(j, '{', "details")
		json_field(j, "ok", check.ok)
		json_end(j, '}')
		json_field(j, "timestamp", report.time)
		json_end(j, '}')
	}
	json_end(j, ']')
	if "no-snapshots" not_in call.flags && call.store != nil {
		json_begin(j, '{', "store")
		json_field(j, "snapshotCount", i64(len(call.store.snapshots)))
		json_field(j, "totalBytes", store_size(call.store))
		json_end(j, '}')
	}
	if "no-config" not_in call.flags {
		json_begin(j, '{', "config")
		json_field(j, "valid", call.config_error == nil)
		json_field(j, "errors", []string{call.config_error.(string)} if call.config_error != nil else {})
		json_end(j, '}')
	}
	if "no-git" not_in call.flags {
		branch, commit := read_git_head(call.workspace)
		json_begin(j, '{', "git")
		json_field(j, "available", branch != "" || commit != "")
		if branch != "" {
			json_field(j, "branch", branch)
		}
		json_end(j, '}')
	}
	json_field(j, "version", VERSION)
	if "no-system" not_in call.flags {
		json_system(call)
	}
	failed := count_failed(report)
	json_begin(j, '{', "summary")
	json_field(j, "info", i64(len(report.checks) - failed))
	json_field(j, "warnings", i64(0))
	json_field(j, "errors", i64(failed))
	json_end(j, '}')
	return nil
}

run_health :: proc(call: ^Call) -> Error {
	report := make_report(call, "no-storage" not_in call.flags, "no-connectivity" not_in call.flags, true)
	j := &call.reply
	json_checks(j, report)
	json_begin(j, '{', "health")
	for check in report.checks {
		json_begin(j, '{', check.name)
		json_field(j, "healthy", check.ok)
		json_field(j, "message", check.detail)
		json_end(j, '}')
	}
	json_end(j, '}')
	json_field(j, "score", i64(max(0, 100 - 25 * count_failed(report))))
	json_begin(j, '[', "issues")
	for check in report.checks {
		if !check.ok {
			json_begin(j, '{')
			json_field(j, "message", check.detail)
			json_end(j, '}')
		}
	}
	json_end(j, ']')
	return nil
}

@(private = "file")
json_system :: proc(call: ^Call) {
	size_text :: proc(bytes: i64) -> string {
		if bytes < 1024 {
			return fmt.aprintf("%d B", bytes)
		}
		if bytes < 1024 * 1024 {
			return fmt.aprintf("%.1f KB", f64(bytes) / 1024)
		}
		return fmt.aprintf("%.1f MB", f64(bytes) / (1024 * 1024))
	}
	branch, commit := read_git_head(call.workspace)
	j := &call.reply
	json_begin(j, '{', "systemInfo")
	json_field(j, "version", VERSION)
	json_field(j, "extensionVersion", VERSION)
	json_field(j, "workspace", shown_path(call.workspace))
	json_field(j, "snapshotLocation", call.config.location)
	json_field(j, "totalSnapshots", i64(len(call.store.snapshots)) if call.store != nil else 0)
	json_field(j, "diskUsage", size_text(store_size(call.store) if call.store != nil else 0))
	json_field(j, "gitRepository", branch != "" || commit != "")
	if branch != "" {
		json_field(j, "gitBranch", branch)
	}
	// The names Node gives them, which scripts know.
	json_field(j, "platform", "win32" when ODIN_OS == .Windows else "darwin" when ODIN_OS == .Darwin else "linux")
	json_field(j, "architecture", "arm64" when ODIN_ARCH == .arm64 else "x64")
	json_end(j, '}')
}

run_system :: proc(call: ^Call) -> Error {
	open(call, .Read) or_return
	json_system(call)
	return nil
}

@(private = "file")
NO_EXTENSION :: "VS Code with the CodeLapse extension is not running here, and nothing else keeps this."

// Only the extension keeps logs and timings. Without it there are none, which
// is an answer and not a failure.
@(private = "file")
from_extension :: proc(call: ^Call, method: string, data: Json_Value) -> (result: Json_Value, there: bool, err: Error) {
	result, there, err = ask_extension(call, method, data)
	if !there {
		err = nil
	}
	return
}

run_performance :: proc(call: ^Call) -> Error {
	data := Json_Value {
		kind = .Object,
	}
	set_path(&data, "includeHistory", {kind = .False if "no-history" in call.flags else .True})
	set_path(&data, "timeRange", {kind = .Text, text = call.flags["time-range"] or_else "1h"})
	result, there := from_extension(call, "getPerformanceMetrics", data) or_return
	metrics, history := Json_Value{kind = .Object}, Json_Value{kind = .List}
	if there {
		metrics = json_get(result, "metrics") or_else metrics
		history = json_get(result, "history") or_else history
	}
	json_value(&call.reply, "metrics", metrics)
	json_value(&call.reply, "history", history)
	if !there {
		json_field(&call.reply, "message", NO_EXTENSION)
	}
	return nil
}

run_logs :: proc(call: ^Call) -> Error {
	lines := number_flag(call, "lines") or_return
	data := Json_Value {
		kind = .Object,
	}
	set_path(&data, "lines", {kind = .Number, text = fmt.aprint(lines if lines > 0 else 100)})
	set_path(&data, "level", {kind = .Text, text = call.flags["level"] or_else "all"})
	if since, given := call.flags["since"]; given {
		set_path(&data, "since", {kind = .Text, text = since})
	}
	if "follow" in call.flags {
		return follow_logs(call, data)
	}
	result, there := from_extension(call, "getLogs", data) or_return
	logs, total := Json_Value{kind = .List}, Json_Value{kind = .Number, text = "0"}
	if there {
		logs = json_get(result, "logs") or_else logs
		total = json_get(result, "totalEntries") or_else total
	}
	json_value(&call.reply, "logs", logs)
	json_value(&call.reply, "totalEntries", total)
	if !there {
		json_field(&call.reply, "message", NO_EXTENSION)
	}
	return nil
}

run_clear_logs :: proc(call: ^Call) -> Error {
	data := Json_Value {
		kind = .Object,
	}
	if older, given := call.flags["older-than"]; given {
		set_path(&data, "olderThan", {kind = .Text, text = older})
	}
	if level, given := call.flags["level"]; given {
		set_path(&data, "level", {kind = .Text, text = level})
	}
	result, there := from_extension(call, "clearLogs", data) or_return
	cleared := Json_Value {
		kind = .Number,
		text = "0",
	}
	if there {
		cleared = json_get(result, "clearedEntries") or_else cleared
	}
	json_value(&call.reply, "clearedEntries", cleared)
	json_field(&call.reply, "message", "Logs cleared successfully" if there else NO_EXTENSION)
	return nil
}

run_workspace_info :: proc(call: ^Call) -> Error {
	settings := load_settings(call.workspace) or_return
	json_begin(&call.reply, '{', "workspace")
	json_field(&call.reply, "root", shown_path(call.workspace))
	json_value(&call.reply, "config", redact(settings))
	json_end(&call.reply, '}')
	return nil
}

run_workspace_state :: proc(call: ^Call) -> Error {
	state, _ := ask_extension(call, "getCurrentState", {kind = .Object}) or_return
	json_value(&call.reply, "state", state)
	return nil
}

run_workspace_files :: proc(call: ^Call) -> Error {
	state, _ := ask_extension(call, "getCurrentState", {kind = .Object}) or_return
	changed := json_get(state, "changedFiles") or_else Json_Value{kind = .List}
	opened := json_get(state, "openFiles") or_else Json_Value{kind = .List}
	j := &call.reply
	json_begin(j, '{', "files")
	json_value(j, "openFiles", changed if "changed" in call.flags else opened)
	json_value(j, "changedFiles", changed)
	if active, found := json_get(state, "activeFile"); found {
		json_value(j, "activeFile", active)
	}
	json_end(j, '}')
	return nil
}
