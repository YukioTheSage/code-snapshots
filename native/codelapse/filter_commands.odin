package codelapse

import "core:fmt"
import "core:strings"

@(private = "file")
PAGE_OPTIONS := []Option {
	{"limit", "l", "number", "Show at most this many"},
	{"offset", "", "number", "Leave out this many first"},
}

FILTER_COMMANDS := []Command {
	{"filter favorites", "fav", "", "Show the favorites", PAGE_OPTIONS, run_filter_favorites, nil, nil},
	{"filter tags", "", "<tags>", "Show snapshots with all these comma-separated tags", PAGE_OPTIONS, run_filter_tags, nil, nil},
	{"filter date", "", "<range>", "Show snapshots since a date, or in a range such as 2026-01-01..2026-02-01", PAGE_OPTIONS, run_filter_date, nil, nil},
	{"filter file", "", "<file-path>", "Show snapshots that hold a file or folder", PAGE_OPTIONS, run_filter_file, nil, nil},
	{"filter favorite", "", "<snapshot-id>", "Mark a snapshot as favorite, or remove the mark", {}, run_toggle_favorite, nil, nil},
	{"filter edit-tags", "", "<snapshot-id> <tags>", "Replace a snapshot's tags", {}, run_edit_tags, nil, nil},
	{"filter edit-notes", "", "<snapshot-id> <notes>", "Replace a snapshot's notes", {}, run_edit_notes, nil, nil},
	{"filter edit-task", "", "<snapshot-id> <task-ref>", "Replace a snapshot's task reference", {}, run_edit_task, nil, nil},
}

// Oldest first, as in "snapshot list".
show_matching :: proc(call: ^Call, filter: Snapshot_Filter) -> Error {
	filter := filter
	if filter.until == 0 {
		filter.until = max(i64)
	}
	limit := number_flag(call, "limit") or_return
	offset := number_flag(call, "offset", 0) or_return
	open(call, .Read) or_return
	kept := matching_snapshots(call.store, filter)
	page := kept[min(offset, len(kept)):]
	if limit > 0 {
		page = page[:min(limit, len(page))]
	}
	j := &call.reply
	json_begin(j, '[', "snapshots")
	for snapshot in page {
		json_snapshot(j, "", snapshot)
	}
	json_end(j, ']')
	json_field(j, "totalCount", i64(len(call.store.snapshots)))
	// The API counts what matches, the command what it shows.
	json_field(j, "filteredCount", i64(len(kept) if call.from_api else len(page)))
	return nil
}

run_filter_favorites :: proc(call: ^Call) -> Error {
	return show_matching(call, {favorites = true})
}

run_filter_tags :: proc(call: ^Call) -> Error {
	tags := split_list(call.args[0])
	json_field(&call.reply, "filterTags", tags)
	return show_matching(call, {tags = tags})
}

run_filter_date :: proc(call: ^Call) -> Error {
	from, to := call.args[0], ""
	if dots := strings.index(from, ".."); dots >= 0 {
		from, to = from[:dots], from[dots + 2:]
	}
	filter: Snapshot_Filter
	json_begin(&call.reply, '{', "dateRange")
	if from != "" {
		filter.since = parse_date(from) or_return
		json_field(&call.reply, "from", iso_date(filter.since))
	}
	if to != "" {
		filter.until = parse_date(to, true) or_return
		json_field(&call.reply, "to", iso_date(filter.until))
	}
	json_end(&call.reply, '}')
	return show_matching(call, filter)
}

run_filter_file :: proc(call: ^Call) -> Error {
	path, inside := workspace_path(call.workspace, call.args[0])
	if !inside {
		return errorf("%s is not inside the workspace", call.args[0])
	}
	json_field(&call.reply, "filePath", call.args[0])
	return show_matching(call, {files = {path}})
}

// Any mix of conditions, given through the API.
run_filter :: proc(call: ^Call) -> Error {
	filter := Snapshot_Filter {
		tags      = list_flag(call, "tags"),
		favorites = "favorites" in call.flags,
		search    = strings.to_lower(call.flags["search"]),
		branch    = call.flags["branch"],
	}
	if text, given := call.flags["since"]; given {
		filter.since = parse_date(text) or_return
	}
	if text, given := call.flags["until"]; given {
		filter.until = parse_date(text, true) or_return
	}
	filter.files = chosen_files(call) or_return
	return show_matching(call, filter)
}

@(private = "file")
Edit_Detail :: enum {
	Favorite,
	Tags,
	Notes,
	Task,
}

@(private = "file")
edit_one :: proc(call: ^Call, detail: Edit_Detail) -> Error {
	open(call, .Write) or_return
	snapshot := find_snapshot(call.store, call.args[0]) or_return
	j := &call.reply
	json_field(j, "snapshotId", call.args[0])
	message: string
	switch detail {
	case .Favorite:
		snapshot.is_favorite = !snapshot.is_favorite
		if "favorite" in call.flags || "no-favorite" in call.flags {
			snapshot.is_favorite = "favorite" in call.flags
		}
		json_field(j, "isFavorite", snapshot.is_favorite)
		message = fmt.aprintf("Snapshot %s favorites", "added to" if snapshot.is_favorite else "removed from")
	case .Tags:
		snapshot.tags = call.lists["tags"] or_else split_list(call.args[1])
		json_field(j, "tags", snapshot.tags)
		message = "Snapshot tags updated successfully"
	case .Notes:
		snapshot.notes = call.args[1]
		json_field(j, "notes", snapshot.notes)
		message = "Snapshot notes updated successfully"
	case .Task:
		snapshot.task_reference = call.args[1]
		json_field(j, "taskReference", snapshot.task_reference)
		message = "Snapshot task reference updated successfully"
	}
	save_record(call.store, snapshot^) or_return
	json_field(j, "message", message)
	return nil
}

run_toggle_favorite :: proc(call: ^Call) -> Error {
	return edit_one(call, .Favorite)
}

run_edit_tags :: proc(call: ^Call) -> Error {
	return edit_one(call, .Tags)
}

run_edit_notes :: proc(call: ^Call) -> Error {
	return edit_one(call, .Notes)
}

run_edit_task :: proc(call: ^Call) -> Error {
	return edit_one(call, .Task)
}
