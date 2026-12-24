package codelapse

import "core:fmt"
import "core:slice"
import "core:strings"

FILE_COMMANDS := []Command {
	{"files list", "", "<snapshotId>", "List the files in a snapshot", {
		{"changed-only", "", "", "Only files that changed since the snapshot before it"},
		{"content", "", "", "Also show what is in them"},
		{"pattern", "", "text", "Only files with this in their path"},
		{"sort-by", "", "field", "path, size or modified"},
		{"sort-order", "", "order", "asc or desc"},
	}, run_files_list, nil, nil},
	{"files show", "", "<snapshotId> <filePath>", "Show one file from a snapshot", {
		{"no-content", "", "", "Leave out what is in it"},
		{"no-metadata", "", "", "Accepted for older scripts"},
		{"no-syntax", "", "", "Accepted for older scripts"},
		{"no-line-numbers", "", "", "Accepted for older scripts"},
		{"context", "", "lines", "Accepted for older scripts"},
	}, run_files_show, nil, nil},
	{"files compare", "", "<id1> <id2> <filePath>", "Compare one file in two snapshots", {
		{"context", "c", "lines", "Unchanged lines to show around a change (default 3)"},
		{"ignore-whitespace", "", "", "Lines that differ only in spaces are the same"},
		{"side-by-side", "", "", "Accepted for older scripts"},
	}, run_files_compare, nil, nil},
	{"files restore", "", "<snapshotId> <filePath>", "Restore one file", {
		{"to", "", "path", "Write it here instead"},
		{"no-backup", "", "", "Do not keep a copy of the file that is replaced"},
		{"force", "f", "", "Accepted for older scripts; there is no question to skip"},
	}, run_files_restore, nil, nil},
	{"files history", "", "<filePath>", "Show what happened to a file in each snapshot", {
		{"limit", "l", "number", "Show at most this many (default 50)"},
		{"since", "", "date", "Only since a date (2026-01-31, today, 1h, 2d, 1w)"},
		{"content", "", "", "Also show what was in it"},
		{"sort-order", "", "order", "asc or desc (default)"},
	}, run_files_history, nil, nil},
	{"files export", "", "<snapshotId> <filePath> <outputPath>", "Write one file from a snapshot somewhere in the workspace", {
		{"format", "", "format", "original or json"},
		{"metadata", "", "", "With json: also its size, date and state"},
	}, run_files_export, nil, nil},
}

UTILITY_COMMANDS := []Command {
	{"utility validate", "", "<id>", "Check that a snapshot is complete and undamaged", {}, run_validate, nil, nil},
	{"utility export", "", "<id>", "Write a whole snapshot to one file", {
		{"format", "f", "format", "json or zip"},
		{"output", "o", "path", "Where in the workspace (default: .snapshots/exports)"},
	}, run_export, nil, nil},
}

// ---- One file through time ----

File_Version :: struct {
	status: string,
	// Nothing when it was deleted.
	entry:  Tree_Entry,
	before: Tree_Entry,
}

// What the snapshot says about a file. before is the file in the last full
// snapshot, and moves on to this one. Not ok when it says nothing.
next_version :: proc(store: ^Store, snapshot: ^Snapshot, path: string, before: ^Tree_Entry) -> (version: File_Version, ok: bool) {
	entry, found := find_entry(store, snapshot.root, path)
	if !found || entry.kind == .Dir {
		entry = {}
	}
	version = {"unchanged", entry, before^}
	if entry.kind == .None {
		version.status = "deleted"
	} else if before.kind == .None {
		version.status = "added"
	} else if entry.hash != before.hash || !same_kind(entry.kind, before.kind, snapshot.imported) {
		version.status = "modified"
	}
	ok = entry.kind != .None || (before.kind != .None && covers(snapshot, path))
	if !snapshot.is_selective {
		before^ = entry
	}
	return
}

version_in :: proc(store: ^Store, snapshot: ^Snapshot, path: string) -> (version: File_Version, ok: bool) {
	before: Tree_Entry
	for &other in store.snapshots {
		if other.sequence < snapshot.sequence && !other.is_selective {
			before = {}
			if entry, found := find_entry(store, other.root, path); found && entry.kind != .Dir {
				before = entry
			}
		}
	}
	return next_version(store, snapshot, path, &before)
}

// Lines added and removed, for files that are text.
Line_Counts :: struct {
	from, to:       Hash,
	added, removed: i64,
	counted:        bool,
}

count_changes :: proc(store: ^Store, files: []Line_Counts) {
	Work :: struct {
		store: ^Store,
		files: []Line_Counts,
	}
	work := Work{store, files}
	run_parallel(len(files), &work, proc(work: ^Work, i: int) {
		context.allocator = context.temp_allocator
		file := &work.files[i]
		if file.from == {} || file.to == {} || file.from == file.to {
			return
		}
		old, old_err := get_object(work.store, file.from)
		new, new_err := get_object(work.store, file.to)
		if old_err == nil && new_err == nil && is_text(old) && is_text(new) {
			file.added, file.removed = count_changed_lines(string(old), string(new))
			file.counted = true
		}
	})
}

json_counts :: proc(j: ^Json, counts: Line_Counts) {
	if counts.counted {
		json_field(j, "linesAdded", counts.added)
		json_field(j, "linesRemoved", counts.removed)
	}
}

sorts_down :: proc(call: ^Call, default: string) -> (down: bool, err: Error) {
	order := call.flags["sort-order"] or_else default
	if order != "asc" && order != "desc" {
		return false, errorf("Unknown sort order %q. Use asc or desc.", order)
	}
	return order == "desc", nil
}

// ---- Commands ----

run_files_list :: proc(call: ^Call) -> Error {
	Listed :: struct {
		path, status: string,
		size:         i64,
		counts:       int,
		hash:         Hash,
	}
	sort_by := call.flags["sort-by"] or_else "path"
	if sort_by != "path" && sort_by != "size" && sort_by != "modified" {
		return errorf("Cannot sort by %q. Use path, size or modified.", sort_by)
	}
	down := sorts_down(call, "asc") or_return
	open(call, .Read) or_return
	snapshot := find_snapshot(call.store, call.args[0]) or_return
	changes := changes_since_before(call.store, snapshot) or_return

	listed: [dynamic]Listed
	counts: [dynamic]Line_Counts
	states: map[string]string
	for path in changes.added {
		states[path] = "added"
	}
	for path in changes.modified {
		states[path] = "modified"
	}
	for path, entry in changes.to {
		status := states[path] or_else "unchanged"
		if !strings.contains(path, call.flags["pattern"]) || (status == "unchanged" && "changed-only" in call.flags) {
			continue
		}
		at := -1
		if status == "modified" {
			at = len(counts)
			append(&counts, Line_Counts{from = changes.from[path].hash, to = entry.hash})
		}
		append(&listed, Listed{path, status, entry.size, at, entry.hash})
	}
	for path in changes.deleted {
		if strings.contains(path, call.flags["pattern"]) {
			append(&listed, Listed{path, "deleted", 0, -1, {}})
		}
	}
	count_changes(call.store, counts[:])
	slice.sort_by(listed[:], proc(a, b: Listed) -> bool {return a.path < b.path})
	if sort_by == "size" {
		slice.stable_sort_by(listed[:], proc(a, b: Listed) -> bool {return a.size < b.size})
	}
	if down {
		slice.reverse(listed[:])
	}

	j := &call.reply
	json_field(j, "snapshotId", call.args[0])
	json_begin(j, '[', "files")
	for file in listed {
		json_begin(j, '{')
		json_file_fields(j, file.path, file.size, snapshot.timestamp, file.status)
		if file.counts >= 0 {
			json_counts(j, counts[file.counts])
		}
		if "content" in call.flags && file.status != "deleted" {
			data := get_object(call.store, file.hash) or_return
			json_content(j, "content", data)
			delete(data)
		}
		json_end(j, '}')
	}
	json_end(j, ']')
	json_field(j, "totalFiles", i64(len(changes.to)))
	json_field(j, "changedFiles", i64(len(states) + len(changes.deleted)))
	return nil
}

json_file_fields :: proc(j: ^Json, path: string, size, modified: i64, status: string) {
	json_field(j, "path", path)
	json_field(j, "size", size)
	json_field(j, "modified", modified)
	json_field(j, "status", status)
}

run_files_show :: proc(call: ^Call) -> Error {
	open(call, .Read) or_return
	snapshot := find_snapshot(call.store, call.args[0]) or_return
	data := read_file_in(call, snapshot, call.args[1]) or_return
	path, _ := workspace_path(call.workspace, call.args[1])
	version, _ := version_in(call.store, snapshot, path)
	j := &call.reply
	json_field(j, "snapshotId", call.args[0])
	json_field(j, "filePath", call.args[1])
	json_begin(j, '{', "file")
	json_file_fields(j, path, i64(len(data)), snapshot.timestamp, version.status)
	json_end(j, '}')
	if "no-content" in call.flags {
		json_field(j, "content", "")
	} else {
		json_content(j, "content", data)
	}
	return nil
}

run_files_compare :: proc(call: ^Call) -> Error {
	around := 3
	if "context" in call.flags {
		around = number_flag(call, "context", 0) or_return
	}
	path, inside := workspace_path(call.workspace, call.args[2])
	if !inside {
		return errorf("%s is not inside the workspace", call.args[2])
	}
	open(call, .Read) or_return
	texts: [2]string
	hashes: [2]Hash
	found_any, all_text := false, true
	for &text, i in texts {
		snapshot := find_snapshot(call.store, call.args[i]) or_return
		entry, found := find_entry(call.store, snapshot.root, path)
		if found && entry.kind != .Dir {
			found_any = true
			hashes[i] = entry.hash
			data := get_object(call.store, entry.hash) or_return
			all_text &&= is_text(data)
			text = string(data)
		}
	}
	if !found_any {
		return errorf("File %s is in neither snapshot", call.args[2])
	}

	j := &call.reply
	json_field(j, "snapshotId1", call.args[0])
	json_field(j, "snapshotId2", call.args[1])
	json_field(j, "filePath", call.args[2])
	json_field(j, "identical", hashes[0] == hashes[1])
	if !all_text {
		json_field(j, "binary", true)
		json_field(j, "differences", []string{})
		json_begin(j, '{', "summary")
		json_end(j, '}')
		return nil
	}
	diff := diff_texts(texts[0], texts[1], "ignore-whitespace" in call.flags)
	line :: proc(j: ^Json, kind, content: string) {
		json_begin(j, '{')
		json_field(j, "type", kind)
		json_field(j, "content", content)
		json_end(j, '}')
	}
	json_begin(j, '[', "differences")
	at: Hunk_Place
	for hunk in next_hunk(diff, &at, around) {
		old_start, new_start := hunk_starts(hunk)
		json_begin(j, '{')
		json_field(j, "type", "header")
		json_field(j, "content", fmt.aprintf("@@ -%d,%d +%d,%d @@", old_start, hunk.old_count, new_start, hunk.new_count))
		json_field(j, "oldStart", i64(old_start))
		json_field(j, "oldLength", i64(hunk.old_count))
		json_field(j, "newStart", i64(new_start))
		json_field(j, "newLength", i64(hunk.new_count))
		json_end(j, '}')
		x, y := hunk.old, hunk.new
		for edit in hunk.edits {
			switch edit {
			case .Same:
				line(j, "context", diff.new[y])
				x, y = x + 1, y + 1
			case .Delete:
				line(j, "delete", diff.old[x])
				x += 1
			case .Insert:
				line(j, "insert", diff.new[y])
				y += 1
			}
		}
	}
	json_end(j, ']')
	counts: [Edit]i64
	for edit in diff.edits {
		counts[edit] += 1
	}
	json_begin(j, '{', "summary")
	json_field(j, "linesAdded", counts[.Insert])
	json_field(j, "linesRemoved", counts[.Delete])
	json_field(j, "linesUnchanged", counts[.Same])
	json_end(j, '}')
	return nil
}

// The full path of a file this command may create or replace. It is in the
// workspace, not reached through a link, and no part of git or the store.
writable_path :: proc(call: ^Call, typed: string) -> (full: string, stat: Stat, err: Error) {
	path, inside := workspace_path(call.workspace, typed)
	if !inside {
		return "", {}, errorf("%s is not inside the workspace", typed)
	}
	if is_under(path, join_path(call.config.location, "store")) {
		return "", {}, errorf("%s belongs to the snapshots", typed)
	}
	full = call.workspace
	parts := strings.split(path, "/")
	for part, i in parts {
		if is_git_name(part) {
			return "", {}, errorf("%s belongs to git", typed)
		}
		full = join_path(full, part)
		fs_err: Fs_Error
		stat, fs_err = fs_lstat(full)
		if fs_err == .Not_Found {
			return join_path(call.workspace, path), {}, nil
		}
		if fs_err != .None {
			return "", {}, errorf("Cannot look at %s: %s", full, fs_error_text(fs_err))
		}
		last := i == len(parts) - 1
		if stat.kind != (.File if last else .Dir) {
			return "", {}, errorf("Refusing to write %s: %s is %s", typed, full, "a link" if stat.kind == .Link else "in the way")
		}
	}
	return full, stat, nil
}

write_into_workspace :: proc(full: string, data: []u8, mode: u32) -> Error {
	folder := parent_path(full)
	err := make_dirs(folder)
	if err == .None {
		err = write_file_safely(full, data, folder, mode)
	}
	if err != .None {
		return errorf("Cannot write %s: %s", full, fs_error_text(err))
	}
	return nil
}

run_files_restore :: proc(call: ^Call) -> Error {
	target := call.flags["to"] or_else call.args[1]
	full, stat := writable_path(call, target) or_return
	path, inside := workspace_path(call.workspace, call.args[1])
	open(call, .Read) or_return
	snapshot := find_snapshot(call.store, call.args[0]) or_return
	entry, found := find_entry(call.store, snapshot.root, path)
	if !inside || !found || entry.kind == .Dir {
		return errorf("File %s not found in snapshot %s", call.args[1], snapshot.id)
	}
	if entry.kind == .Link {
		return errorf("%s is a link. Use \"snapshot restore %s --files %s\".", call.args[1], snapshot.id, path)
	}
	data := get_object(call.store, entry.hash) or_return

	j := &call.reply
	json_field(j, "snapshotId", call.args[0])
	json_field(j, "filePath", call.args[1])
	json_field(j, "targetPath", target)
	mode := stat.mode if stat.kind == .File else FS_MODE_EXEC if entry.kind == .Exec else 0
	if stat.kind == .File {
		old, _, read_err := fs_read(full)
		if read_err == .None && string(old) == string(data) {
			json_field(j, "message", "The file is already like this")
			return nil
		}
		if "no-backup" not_in call.flags {
			if read_err != .None {
				return errorf("Cannot keep a copy of %s: %s", full, fs_error_text(read_err))
			}
			date, _ := strings.replace_all(iso_date(now_ms()), ":", "-")
			date, _ = strings.replace_all(date, ".", "-")
			backup := strings.concatenate({full, ".backup-", date})
			if err := fs_create(backup, old, stat.mode, .Full); err != .None {
				return errorf("Cannot keep a copy in %s: %s", backup, fs_error_text(err))
			}
			json_field(j, "backupPath", shown_path(backup))
		}
	}
	write_into_workspace(full, data, mode) or_return
	json_field(j, "message", "File restored successfully")
	return nil
}

run_files_history :: proc(call: ^Call) -> Error {
	Version :: struct {
		using version: File_Version,
		snapshot:      ^Snapshot,
	}
	path, inside := workspace_path(call.workspace, call.args[0])
	if !inside {
		return errorf("%s is not inside the workspace", call.args[0])
	}
	since := parse_date(call.flags["since"]) or_return if "since" in call.flags else 0
	limit := number_flag(call, "limit") or_return
	if limit == 0 {
		limit = 50
	}
	down := sorts_down(call, "desc") or_return
	open(call, .Read) or_return
	versions: [dynamic]Version
	before: Tree_Entry
	for &snapshot in call.store.snapshots {
		if version, ok := next_version(call.store, &snapshot, path, &before); ok && snapshot.timestamp >= since {
			append(&versions, Version{version, &snapshot})
		}
	}
	if down {
		slice.reverse(versions[:])
	}
	shown := versions[:min(limit, len(versions))]
	counts := make([]Line_Counts, len(shown))
	for version, i in shown {
		if version.status == "modified" {
			counts[i] = {
				from = version.before.hash,
				to   = version.entry.hash,
			}
		}
	}
	count_changes(call.store, counts)

	j := &call.reply
	json_field(j, "filePath", call.args[0])
	json_begin(j, '[', "history")
	for version, i in shown {
		json_begin(j, '{')
		json_begin(j, '{', "snapshot")
		json_field(j, "id", version.snapshot.id)
		json_field(j, "timestamp", version.snapshot.timestamp)
		json_field(j, "description", version.snapshot.description)
		json_field(j, "tags", version.snapshot.tags)
		json_end(j, '}')
		json_begin(j, '{', "file")
		json_field(j, "status", version.status)
		json_field(j, "deleted", version.status == "deleted")
		json_field(j, "modified", version.status == "modified")
		json_field(j, "hasContent", version.status != "deleted")
		json_field(j, "size", version.entry.size)
		json_counts(j, counts[i])
		json_end(j, '}')
		if "content" in call.flags && version.status != "deleted" {
			data := get_object(call.store, version.entry.hash) or_return
			json_content(j, "content", data)
		}
		json_end(j, '}')
	}
	json_end(j, ']')
	json_field(j, "totalVersions", i64(len(versions)))
	return nil
}

run_files_export :: proc(call: ^Call) -> Error {
	format := call.flags["format"] or_else "original"
	if format != "original" && format != "json" {
		return errorf("Unknown format %q. Use original or json.", format)
	}
	full, stat := writable_path(call, call.args[2]) or_return
	open(call, .Read) or_return
	snapshot := find_snapshot(call.store, call.args[0]) or_return
	data := read_file_in(call, snapshot, call.args[1]) or_return
	if format == "json" {
		path, _ := workspace_path(call.workspace, call.args[1])
		file: Json
		json_begin(&file, '{')
		json_field(&file, "snapshotId", snapshot.id)
		json_field(&file, "filePath", path)
		json_content(&file, "content", data)
		if "metadata" in call.flags {
			version, _ := version_in(call.store, snapshot, path)
			json_begin(&file, '{', "metadata")
			json_field(&file, "size", i64(len(data)))
			json_field(&file, "timestamp", snapshot.timestamp)
			json_field(&file, "status", version.status)
			json_end(&file, '}')
		}
		json_end(&file, '}')
		value := json_parse(strings.to_string(file.out)) or_return
		out := strings.builder_make()
		json_pretty(&out, value)
		strings.write_byte(&out, '\n')
		data = out.buf[:]
	}
	write_into_workspace(full, data, stat.mode) or_return
	j := &call.reply
	json_field(j, "snapshotId", call.args[0])
	json_field(j, "filePath", call.args[1])
	json_field(j, "outputPath", shown_path(full))
	json_field(j, "format", format)
	json_field(j, "message", "File exported successfully")
	return nil
}

run_validate :: proc(call: ^Call) -> Error {
	open(call, .Read) or_return
	snapshot, find_err := find_snapshot(call.store, call.args[0])
	missing, corrupted, errors: [dynamic]string
	if find_err != nil {
		append(&errors, find_err.(string))
	} else {
		for file in check_snapshots(call.store, {snapshot^}) {
			append(&errors, broken_text(file))
			if file.path != "" {
				append(&missing if file.missing else &corrupted, file.path)
			}
		}
	}
	j := &call.reply
	json_begin(j, '{', "validation")
	json_field(j, "isValid", len(errors) == 0)
	json_field(j, "exists", find_err == nil)
	json_field(j, "hasIntegrityIssues", find_err == nil && len(errors) > 0)
	json_field(j, "missingFiles", missing[:])
	json_field(j, "corruptedFiles", corrupted[:])
	json_field(j, "errors", errors[:])
	json_end(j, '}')
	json_field(j, "message", "Snapshot is valid" if len(errors) == 0 else "Snapshot has issues")
	return nil
}

run_export :: proc(call: ^Call) -> Error {
	format := call.flags["format"] or_else "json"
	if format != "json" && format != "zip" {
		return errorf("Unknown format %q. Use json or zip.", format)
	}
	open(call, .Read) or_return
	snapshot := find_snapshot(call.store, call.args[0]) or_return
	output := call.flags["output"] or_else fmt.aprintf("%s/exports/%s.%s", call.config.location, snapshot.id, format)
	full, stat := writable_path(call, output) or_return
	size: i64
	if format == "json" {
		file: Json
		json_snapshot_with_files(&file, "", call.store, snapshot^) or_return
		strings.write_byte(&file.out, '\n')
		write_into_workspace(full, file.out.buf[:], stat.mode) or_return
		size = i64(len(file.out.buf))
	} else {
		size = write_zip(call.store, snapshot, full) or_return
	}
	j := &call.reply
	json_begin(j, '{', "export")
	json_field(j, "success", true)
	json_field(j, "exportPath", shown_path(full))
	json_field(j, "format", format)
	json_field(j, "size", size)
	json_end(j, '}')
	json_field(j, "message", fmt.aprintf("Snapshot exported to %s", shown_path(full)))
	return nil
}
