package codelapse

import "core:crypto/legacy/sha1"
import "core:fmt"
import "core:os"
import "core:slice"
import "core:strconv"
import "core:strings"

// The git commands. Each asks git a fixed number of questions, however many
// files there are, and those that do not depend on each other run together.

// Set for hooks that run while a snapshot is being committed.
COMMITTING :: "CODELAPSE_COMMITTING"

GIT_COMMANDS := []Command {
	{"git info", "", "", "Show the branch, commit and remote", {}, run_git_info, nil, nil},
	{"git branches", "", "", "List the branches", {}, run_git_branches, nil, nil},
	{"git branch", "", "<name>", "Create a branch", {
		{"checkout", "c", "", "Also switch to it"},
	}, run_git_branch, nil, nil},
	{"git checkout", "", "<name>", "Switch to a branch", {}, run_git_checkout, nil, nil},
	{"git delete-branch", "", "<name>", "Delete a branch", {
		{"force", "f", "", "Also when it is not merged"},
	}, run_git_delete_branch, nil, nil},
	{"git commit", "", "<snapshot-id>", "Make a git commit from a snapshot", {
		{"message", "m", "message", "Commit message"},
		{"branch", "b", "name", "Create a new branch for the commit"},
		{"include-untracked", "u", "", "Also files git does not track yet"},
		{"push", "p", "", "Push the commit"},
	}, run_git_commit, nil, nil},
	{"git auto-commit", "", "<operation>", "Take a snapshot before a git operation", {
		{"description", "d", "text", "Snapshot description"},
		{"include-untracked", "u", "", "Only recorded in the notes"},
	}, run_git_auto_commit, nil, nil},
	{"git compare", "", "<snapshot-id> <commit-hash>", "Compare a snapshot with a commit", {
		{"files", "f", "", "Also count lines and list the files by kind of change"},
	}, run_git_compare, nil, nil},
	{"git changes", "", "", "List files that differ from the last commit", {}, run_git_changes, nil, nil},
	{"git log", "", "", "List the last commits", {
		{"limit", "l", "number", "How many (default 10)"},
	}, run_git_log, nil, nil},
	{"git install-hooks", "", "", "Take a snapshot before every rebase, merge and push", {}, run_install_hooks, nil, nil},
	{"git uninstall-hooks", "", "", "Remove what install-hooks added", {}, run_uninstall_hooks, nil, nil},
}

need_repository :: proc(call: ^Call) -> Error {
	_, err := repository_prefix(call.workspace)
	return err
}

list_branches :: proc(text: string) -> []string {
	return strings.split_lines(strings.trim_space(text)) if strings.trim_space(text) != "" else nil
}

BRANCH_ARGS := []string{"for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"}

run_git_info :: proc(call: ^Call) -> Error {
	need_repository(call) or_return
	asked_status := start_git(call.workspace, STATUS_ARGS)
	asked_branches := start_git(call.workspace, BRANCH_ARGS)
	asked_remote := start_git(call.workspace, {"remote", "get-url", "origin"})
	status_text, status_err := finish_git(asked_status)
	branches, branches_err := finish_git(asked_branches)
	remote, remote_err := finish_git(asked_remote)
	if status_err != nil {
		return status_err
	}
	if branches_err != nil {
		return branches_err
	}
	status := parse_status(status_text)
	json_field(&call.reply, "currentBranch", status.branch)
	if status.commit != "" {
		json_field(&call.reply, "commitHash", status.commit)
	}
	if remote_err == nil {
		json_field(&call.reply, "remoteUrl", strings.trim_space(remote))
	}
	json_field(&call.reply, "hasChanges", len(status.changes) > 0)
	json_field(&call.reply, "branches", list_branches(branches))
	return nil
}

run_git_branches :: proc(call: ^Call) -> Error {
	need_repository(call) or_return
	branches := run_git(call.workspace, BRANCH_ARGS) or_return
	current, _ := read_git_head(call.workspace)
	json_field(&call.reply, "currentBranch", current)
	json_field(&call.reply, "branches", list_branches(branches))
	return nil
}

check_branch_name :: proc(name: string) -> Error {
	good := name != "" && name[0] != '-'
	for c in transmute([]u8)name {
		switch c {
		case 'a' ..= 'z', 'A' ..= 'Z', '0' ..= '9', '.', '_', '/', '-':
		case:
			good = false
		}
	}
	if !good {
		return errorf("Invalid branch name \"%s\". Only alphanumeric characters, dots, slashes, hyphens, and underscores are allowed.", name)
	}
	return nil
}

run_git_branch :: proc(call: ^Call) -> Error {
	name := call.args[0]
	check_branch_name(name) or_return
	need_repository(call) or_return
	checkout := "checkout" in call.flags
	if checkout {
		run_git(call.workspace, {"checkout", "-q", "-b", name}) or_return
	} else {
		run_git(call.workspace, {"branch", name}) or_return
	}
	json_field(&call.reply, "branch", name)
	json_field(&call.reply, "checkout", checkout)
	return nil
}

run_git_checkout :: proc(call: ^Call) -> Error {
	name := call.args[0]
	check_branch_name(name) or_return
	need_repository(call) or_return
	// The dashes say that this is not the name of a file.
	run_git(call.workspace, {"checkout", "-q", name, "--"}) or_return
	json_field(&call.reply, "branch", name)
	return nil
}

run_git_delete_branch :: proc(call: ^Call) -> Error {
	name := call.args[0]
	check_branch_name(name) or_return
	need_repository(call) or_return
	run_git(call.workspace, {"branch", "-D" if "force" in call.flags else "-d", name}) or_return
	json_field(&call.reply, "branch", name)
	json_field(&call.reply, "deleted", true)
	return nil
}

run_git_changes :: proc(call: ^Call) -> Error {
	prefix := repository_prefix(call.workspace) or_return
	text := run_git(call.workspace, {"status", "--porcelain=v2", "-z", "--untracked-files=all", "--", "."}) or_return
	status := parse_status(text)
	j := &call.reply
	json_begin(j, '[', "changes")
	for change in status.changes {
		json_begin(j, '{')
		json_field(j, "file", strings.trim_prefix(change.path, prefix))
		json_field(j, "status", change.status)
		if change.from != "" {
			json_field(j, "from", strings.trim_prefix(change.from, prefix))
		}
		json_field(j, "staged", change.staged)
		json_end(j, '}')
	}
	json_end(j, ']')
	json_field(j, "total", i64(len(status.changes)))
	return nil
}

run_git_log :: proc(call: ^Call) -> Error {
	limit := 10
	if text, given := call.flags["limit"]; given {
		ok: bool
		limit, ok = strconv.parse_int(text, 10)
		if !ok || limit < 1 {
			return errorf("Invalid limit %q. Use a number of at least 1.", text)
		}
	}
	need_repository(call) or_return
	// Any other character can be part of a message or a name.
	text := run_git(call.workspace, {"log", "-z", fmt.aprintf("-n%d", limit), "--no-decorate", "--no-show-signature", "--format=%H%x00%s%x00%an%x00%ai"}) or_return
	j := &call.reply
	total := 0
	json_begin(j, '[', "commits")
	for hash in strings.split_iterator(&text, "\x00") {
		message, _ := strings.split_iterator(&text, "\x00")
		author, _ := strings.split_iterator(&text, "\x00")
		date, _ := strings.split_iterator(&text, "\x00")
		if hash == "" {
			continue
		}
		json_begin(j, '{')
		json_field(j, "hash", hash)
		json_field(j, "message", message)
		json_field(j, "author", author)
		json_field(j, "date", date)
		json_end(j, '}')
		total += 1
	}
	json_end(j, ']')
	json_field(j, "total", i64(total))
	return nil
}

// Takes a snapshot before a git operation. Hooks use this.
run_git_auto_commit :: proc(call: ^Call) -> Error {
	operation := call.args[0]
	if strings.trim_space(operation) == "" {
		return "The operation must not be empty"
	}
	json_field(&call.reply, "operation", operation)
	if os.get_env(COMMITTING, context.allocator) != "" {
		// This hook belongs to "git commit <snapshot>", which holds the
		// store and has just checked that nothing is unsaved.
		json_field(&call.reply, "message", fmt.aprintf("No auto-snapshot needed before %s", operation))
		return nil
	}
	description := call.flags["description"]
	if strings.trim_space(description) == "" {
		description = strings.concatenate({"Auto-snapshot before ", operation})
	}
	open(call, .Write) or_return
	snapshot := create_snapshot(call.store, call.config, {
		description = description,
		tags = []string{"auto", "git"},
		notes = fmt.aprintf("Created automatically before the git operation \"%s\" (includeUntracked: %v).", operation, "include-untracked" in call.flags),
	}) or_return
	json_begin(&call.reply, '{', "snapshot")
	json_field(&call.reply, "id", snapshot.id)
	json_field(&call.reply, "description", snapshot.description)
	json_end(&call.reply, '}')
	json_field(&call.reply, "message", fmt.aprintf("Auto-snapshot created before %s", operation))
	json_skipped(&call.reply, snapshot.skipped)
	return nil
}

// ---- Commit a snapshot ----

// Works like a restore: the files are changed, git makes the commit, and only
// then is the journal removed. Whatever goes wrong before that, the files, the
// index and the branch end up as they were.
run_git_commit :: proc(call: ^Call) -> Error {
	workspace := call.workspace
	new_branch, has_branch := call.flags["branch"]
	if has_branch {
		check_branch_name(new_branch) or_return
	}
	message, has_message := call.flags["message"]
	if has_message && strings.trim_space(message) == "" {
		return "Commit message must not be empty"
	}
	prefix := repository_prefix(workspace) or_return
	open(call, .Write) or_return
	store := call.store
	target := new_clone((find_snapshot(store, call.args[0]) or_return)^)

	asked_status := start_git(workspace, STATUS_ARGS)
	asked_files := start_git(workspace, {"ls-files", "-z"})
	status_text, status_err := finish_git(asked_status)
	files_text, files_err := finish_git(asked_files)
	if status_err != nil {
		return status_err
	}
	if files_err != nil {
		return files_err
	}
	status := parse_status(status_text)
	snapshots := strings.concatenate({prefix, call.config.location})
	for change in status.changes {
		path := strings.trim_suffix(change.path, "/")
		if !change.staged && is_under(path, snapshots) {
			continue
		}
		if change.status == "untracked" && is_under(snapshots, path) && holds_only_snapshots(workspace, prefix, path, snapshots) {
			continue
		}
		// Elsewhere in a larger repository only what is staged matters,
		// because it would become part of this commit.
		if change.staged || prefix == "" || strings.has_prefix(change.path, prefix) {
			return "Refusing to write the snapshot over a dirty working tree: commit or stash your changes first (`git status` lists them)."
		}
	}
	tracked: map[string]struct{}
	for path in strings.split_iterator(&files_text, "\x00") {
		tracked[path] = {}
	}

	r := Restore {
		store   = store,
		target  = target,
		by_file = true,
	}
	left_out := plan_commit(&r, call, tracked) or_return
	if len(r.deletes) + len(r.writes) == 0 {
		if len(left_out) > 0 {
			return errorf(
				"Snapshot %s only adds files git has not tracked (%s); nothing was staged or written. Re-run with -u, --include-untracked to include them.",
				target.id,
				name_some(left_out),
			)
		}
		return errorf("Snapshot %s matches the working tree; there is nothing to commit.", target.id)
	}
	check_stored(&r) or_return
	keep_for_undo(&r) or_return

	if !has_message {
		message = fmt.aprintf("Snapshot %s: %s", target.id, target.description if target.description != "" else "No description")
	}
	journal := carry_out(&r, status.commit if status.commit != "" else "none") or_return
	commit, commit_err := make_commit(&r, new_branch, message)
	if commit_err != nil {
		reason := commit_err.(string)
		if undo_err := undo_restore(store, &journal); undo_err != nil {
			return errorf("%s. %s", reason, undo_err.(string))
		}
		_, _ = run_git(workspace, {"reset", "-q"})
		if has_branch {
			drop_new_branch(workspace, status, new_branch)
		}
		return errorf("Nothing was committed and the files are as they were. %s", reason)
	}
	crash_point()
	remove_journal(store) or_return
	// Hooks that run on a push may want the store.
	close_store(store)

	branch := new_branch if has_branch else status.branch
	if "push" in call.flags {
		args := []string{"push"}
		if has_branch || status.upstream == "" {
			args = []string{"push", "-u", "origin", branch}
		}
		if _, err := run_git(workspace, args); err != nil {
			return errorf("Commit %s was made, but not pushed. %s", commit, err.(string))
		}
	}
	json_field(&call.reply, "snapshotId", call.args[0])
	json_field(&call.reply, "commitHash", commit)
	json_field(&call.reply, "branch", branch)
	json_field(&call.reply, "message", message)
	for path in left_out {
		append(&r.result.skipped, Skipped{path = path, reason = "git does not track this file; use -u to include it"})
	}
	json_skipped(&call.reply, r.result.skipped[:])
	return nil
}

// git names a folder in which it tracks nothing as a whole. The snapshot
// folder can be all there is in it.
holds_only_snapshots :: proc(workspace, prefix, path, snapshots: string) -> bool {
	if !strings.has_prefix(path, prefix) {
		return false
	}
	text, err := run_git(workspace, {"ls-files", "-z", "--others", "--exclude-standard", "--", path[len(prefix):]}, settings = {"GIT_LITERAL_PATHSPECS=1"})
	if err != nil {
		return false
	}
	for file in strings.split_iterator(&text, "\x00") {
		if file != "" && !is_under(strings.concatenate({prefix, file}), snapshots) {
			return false
		}
	}
	return true
}

// Lists the changes the commit can hold. What git does not track is only
// written when that was asked for, and is never deleted.
plan_commit :: proc(r: ^Restore, call: ^Call, tracked: map[string]struct{}) -> (left_out: []string, err: Error) {
	if r.target.is_selective {
		select_files(r, nil) or_return
	} else {
		scan := scan_workspace(r.store, call.config, false) or_return
		compare_folders(r, scan, scan.root, r.target.root, "") or_return
	}
	mine := make([dynamic]string)
	for path in r.have {
		if path not_in tracked && path not_in r.want {
			append(&mine, path)
		}
	}
	for path in mine {
		delete_key(&r.have, path)
	}

	new_paths := make([dynamic]string)
	for path in r.want {
		if path not_in tracked {
			append(&new_paths, path)
		}
	}
	slice.sort(new_paths[:])
	if "include-untracked" in call.flags && len(new_paths) > 0 {
		// git refuses files it is told to ignore. It ends with an error
		// when there are none of those.
		list := strings.join(new_paths[:], "\x00")
		text, _ := run_git(call.workspace, {"check-ignore", "-z", "--stdin"}, transmute([]u8)list)
		clear(&new_paths)
		for path in strings.split_iterator(&text, "\x00") {
			if path != "" {
				append(&new_paths, path)
			}
		}
	}
	for path in new_paths {
		delete_key(&r.want, path)
		delete_key(&r.have, path)
	}
	if !r.target.is_selective {
		plan_deletes(r) or_return
	}
	plan_writes(r) or_return
	return new_paths[:], nil
}

name_some :: proc(paths: []string) -> string {
	SHOWN :: 5
	text := strings.join(paths[:min(SHOWN, len(paths))], ", ")
	return fmt.aprintf("%s and %d more", text, len(paths) - SHOWN) if len(paths) > SHOWN else text
}

// git has all of these files, so they need no backup snapshot. The store
// needs their content until the commit is made.
keep_for_undo :: proc(r: ^Restore) -> Error {
	for list in ([2][]Change{r.deletes[:], r.writes[:]}) {
		for change in list {
			hash, _ := hash_from_hex(change.before.hash)
			if change.before.kind == .None || has_object(r.store, hash) {
				continue
			}
			full := join_path(r.store.workspace, change.path)
			data: []u8
			err: Fs_Error
			if change.before.kind == .Link {
				target: string
				target, err = fs_read_link(full)
				data = transmute([]u8)target
			} else {
				data, _, err = fs_read(full)
			}
			if err != .None || put_object(r.store, data) != hash {
				return errorf("Nothing was changed. %s was edited while the commit was being prepared. Try again.", change.path)
			}
			delete(data)
		}
	}
	return finish_writer(r.store)
}

make_commit :: proc(r: ^Restore, new_branch, message: string) -> (commit: string, err: Error) {
	workspace := r.store.workspace
	if new_branch != "" {
		run_git(workspace, {"checkout", "-q", "-b", new_branch}) or_return
		crash_point()
	}
	list := strings.builder_make()
	for changes in ([2][]Change{r.deletes[:], r.writes[:]}) {
		for change in changes {
			strings.write_string(&list, change.path)
			strings.write_byte(&list, 0)
		}
	}
	// This takes paths as they are, and any number of them.
	run_git(workspace, {"update-index", "--add", "--remove", "--replace", "-z", "--stdin"}, list.buf[:]) or_return
	crash_point()
	staged := run_git(workspace, {"diff", "--cached", "--name-only", "-z"}) or_return
	if staged == "" {
		return "", errorf("Snapshot %s is the same as the working tree for git; there is nothing to commit.", r.target.id)
	}
	run_git(workspace, {"commit", "-q", "-m", message}, settings = {COMMITTING + "=1"}) or_return
	commit = strings.trim_space(run_git(workspace, {"rev-parse", "HEAD"}) or_return)
	return
}

// Goes back without touching any files, as they are already as before.
drop_new_branch :: proc(workspace: string, before: Git_Status, name: string) {
	if current, _ := read_git_head(workspace); current != name || before.branch == name {
		return
	}
	err: Error
	if before.branch == "HEAD" {
		_, err = run_git(workspace, {"checkout", "-q", "--detach"})
	} else {
		_, err = run_git(workspace, {"symbolic-ref", "HEAD", strings.concatenate({"refs/heads/", before.branch})})
	}
	if err == nil && before.commit != "" {
		_, err = run_git(workspace, {"branch", "-q", "-D", name})
	}
	if err != nil {
		warn("Warning: the new branch %s could not be removed: %s", name, err.(string))
	}
}

// ---- Compare a snapshot with a commit ----

Commit_File :: struct {
	kind: Kind,
	id:   string,
	size: i64,
}

Commit_Difference :: struct {
	path:           string,
	change:         string,
	old:            Commit_File,
	new:            Tree_Entry,
	old_data:       string,
	counted:        bool,
	added, removed: i64,
}

run_git_compare :: proc(call: ^Call) -> Error {
	typed := call.args[1]
	good := len(typed) >= 4 && len(typed) <= 64
	for c in transmute([]u8)typed {
		switch c {
		case '0' ..= '9', 'a' ..= 'f', 'A' ..= 'F':
		case:
			good = false
		}
	}
	if !good {
		return errorf("Invalid commit hash: \"%s\"", typed)
	}
	need_repository(call) or_return
	asked := start_git(call.workspace, {"ls-tree", "-r", "-l", "-z", strings.concatenate({typed, "^{commit}"})})
	open_err := open(call, .Read)
	listing, list_err := finish_git(asked)
	if open_err != nil {
		return open_err
	}
	snapshot := find_snapshot(call.store, call.args[0]) or_return
	if list_err != nil {
		return list_err
	}
	committed: map[string]Commit_File
	modules: [dynamic]string
	for line in strings.split_iterator(&listing, "\x00") {
		// <mode> <type> <id> <size>\t<path>
		tab := strings.index_byte(line, '\t')
		words := strings.fields(line[:max(tab, 0)])
		if len(words) < 4 {
			continue
		}
		path := line[tab + 1:]
		if words[1] != "blob" {
			append(&modules, path)
			continue
		}
		size, _ := strconv.parse_i64_of_base(words[3], 10)
		committed[path] = {.Link if words[0] == "120000" else .File, words[2], size}
	}

	files := flatten_tree(call.store, snapshot.root) or_return
	in_module :: proc(modules: []string, path: string) -> bool {
		for module in modules {
			if is_under(path, module) {
				return true
			}
		}
		return false
	}
	candidates, differences: [dynamic]Commit_Difference
	for path, entry in files {
		if in_module(modules[:], path) {
			continue
		}
		if old, found := committed[path]; found {
			append(&candidates, Commit_Difference{path = path, change = "modified", old = old, new = entry})
		} else {
			append(&differences, Commit_Difference{path = path, change = "added", new = entry})
		}
	}
	find_modified(call.store, candidates[:]) or_return
	for candidate in candidates {
		if candidate.change != "" {
			append(&differences, candidate)
		}
	}
	add_deleted(call, snapshot, files, committed, &differences) or_return
	slice.sort_by(differences[:], proc(a, b: Commit_Difference) -> bool {return a.path < b.path})

	with_files := "files" in call.flags
	read_old_data(call, differences[:], with_files) or_return
	if with_files {
		count_lines(call.store, differences[:])
	}

	j := &call.reply
	json_field(j, "snapshotId", call.args[0])
	json_field(j, "commitHash", typed)
	json_begin(j, '[', "differences")
	lists: [3][dynamic]string
	for difference in differences {
		if difference.change == "" {
			continue
		}
		json_begin(j, '{')
		json_field(j, "file", difference.path)
		json_field(j, "changeType", difference.change)
		if difference.counted {
			json_field(j, "linesAdded", difference.added)
			json_field(j, "linesRemoved", difference.removed)
		}
		json_end(j, '}')
		append(&lists[0 if difference.change == "added" else 1 if difference.change == "modified" else 2], difference.path)
	}
	json_end(j, ']')
	if with_files {
		json_begin(j, '{', "fileChanges")
		json_field(j, "added", lists[0][:])
		json_field(j, "modified", lists[1][:])
		json_field(j, "deleted", lists[2][:])
		json_end(j, '}')
	}
	json_skipped(j, snapshot.skipped)
	return nil
}

// git names content by a hash of its own, so nothing has to be read from git
// to see that a file is the same.
find_modified :: proc(store: ^Store, candidates: []Commit_Difference) -> Error {
	Work :: struct {
		store:      ^Store,
		candidates: []Commit_Difference,
		failed:     []string,
	}
	work := Work{store, candidates, make([]string, len(candidates))}
	run_parallel(len(candidates), &work, proc(work: ^Work, i: int) {
		normal := context.allocator
		context.allocator = context.temp_allocator
		file := &work.candidates[i]
		if (file.old.kind == .Link) != (file.new.kind == .Link) {
			return
		}
		data, err := get_object(work.store, file.new.hash)
		if err != nil {
			work.failed[i] = strings.clone(err.(string), normal)
			return
		}
		if file.new.size == file.old.size && git_id(data, len(file.old.id)) == file.old.id {
			file.change = ""
		} else if file.new.size > file.old.size && file.old.kind != .Link {
			// Files are often checked out with other line endings than
			// they are committed with.
			text, _ := strings.replace_all(string(data), "\r\n", "\n")
			if i64(len(text)) == file.old.size && git_id(transmute([]u8)text, len(file.old.id)) == file.old.id {
				file.change = ""
			}
		}
	})
	for text in work.failed {
		if text != "" {
			return text
		}
	}
	return nil
}

git_id :: proc(data: []u8, length: int) -> string {
	head := fmt.tprintf("blob %d\x00", len(data))
	if length == 64 {
		hash := sha256(transmute([]u8)strings.concatenate({head, string(data)}))
		return hex_text(hash[:])
	}
	ctx: sha1.Context
	hash: [sha1.DIGEST_SIZE]u8
	sha1.init(&ctx)
	sha1.update(&ctx, transmute([]u8)head)
	sha1.update(&ctx, data)
	sha1.final(&ctx, hash[:])
	return hex_text(hash[:])
}

// Files that are only in the commit. The snapshot has to be able to say that
// they were gone, and not just that it did not look.
add_deleted :: proc(call: ^Call, snapshot: ^Snapshot, files: File_Map, committed: map[string]Commit_File, differences: ^[dynamic]Commit_Difference) -> Error {
	r := Restore {
		store  = call.store,
		target = snapshot,
	}
	rules: map[string]^Rules
	known: map[string]struct{}
	if snapshot.imported {
		known = paths_in_old_snapshots(call.store) or_return
	}
	outer: for path, old in committed {
		if path in files || !covers(snapshot, path) || is_under(path, call.config.location) || (snapshot.imported && path not_in known) {
			continue
		}
		for skipped in snapshot.skipped {
			if is_under(path, skipped.path) {
				continue outer
			}
		}
		if !was_ignored(&r, &rules, path) {
			append(differences, Commit_Difference{path = path, change = "deleted", old = old})
		}
	}
	return nil
}

LFS_START :: "version https://git-lfs.github.com/spec/v1\noid sha256:"

// Reads all content that is needed from git in one go: everything to count
// lines, and otherwise only what may be a note that the real file is in LFS.
read_old_data :: proc(call: ^Call, differences: []Commit_Difference, everything: bool) -> Error {
	MAX_LFS_NOTE :: 1024
	wanted := make([dynamic]int)
	ids := strings.builder_make()
	for difference, i in differences {
		if difference.change != "added" && (everything || (difference.change == "modified" && difference.old.size < MAX_LFS_NOTE)) {
			append(&wanted, i)
			fmt.sbprintln(&ids, difference.old.id)
		}
	}
	if len(wanted) == 0 {
		return nil
	}
	out := run_git(call.workspace, {"cat-file", "--batch"}, ids.buf[:]) or_return
	for i in wanted {
		// <id> blob <size>\n<content>\n
		end := strings.index_byte(out, '\n')
		if end < 0 || strings.has_suffix(out[:end], " missing") {
			return errorf("git does not have the content of %s", differences[i].path)
		}
		size := int(differences[i].old.size)
		if len(out) < end + size + 2 {
			return "git cat-file gave less than it should"
		}
		differences[i].old_data = out[end + 1:][:size]
		out = out[end + size + 2:]
		if text := differences[i].old_data; strings.has_prefix(text, LFS_START) {
			hash := differences[i].new.hash
			if strings.has_prefix(text[len(LFS_START):], hex_text(hash[:])) {
				differences[i].change = ""
			}
		}
	}
	return nil
}

count_lines :: proc(store: ^Store, differences: []Commit_Difference) {
	Work :: struct {
		store:       ^Store,
		differences: []Commit_Difference,
	}
	work := Work{store, differences}
	run_parallel(len(differences), &work, proc(work: ^Work, i: int) {
		context.allocator = context.temp_allocator
		difference := &work.differences[i]
		new: string
		if difference.new.kind != .None {
			data, err := get_object(work.store, difference.new.hash)
			if err != nil {
				return
			}
			new = string(data)
		}
		old := difference.old_data
		if !is_text(transmute([]u8)old) || !is_text(transmute([]u8)new) {
			return
		}
		difference.added, difference.removed = count_changed_lines(old, new)
		difference.counted = true
	})
}
