package codelapse

import "core:strings"

// Reads the branch and commit straight from the .git folder, so git does not
// have to be installed or started.
read_git_head :: proc(workspace: string) -> (branch, commit: string) {
	git_dir: string
	for dir := workspace;; dir = parent_path(dir) {
		path := join_path(dir, ".git")
		stat, err := fs_stat(path)
		if err == .None && stat.kind == .Dir {
			git_dir = path
			break
		}
		if err == .None && stat.kind == .File {
			// A linked worktree or submodule names the real folder.
			text := read_text(path)
			if !strings.has_prefix(text, "gitdir: ") {
				return
			}
			git_dir = text[len("gitdir: "):]
			if !is_full_path(git_dir) {
				git_dir = join_path(dir, git_dir)
			}
			break
		}
		if dir == "" || parent_path(dir) == dir {
			return
		}
	}

	head := read_text(join_path(git_dir, "HEAD"))
	if !strings.has_prefix(head, "ref: ") {
		return "HEAD" if is_commit(head) else "", head if is_commit(head) else ""
	}
	ref := head[len("ref: "):]
	branch = strings.trim_prefix(ref, "refs/heads/")
	common := git_dir
	if text := read_text(join_path(git_dir, "commondir")); text != "" {
		common = text if is_full_path(text) else join_path(git_dir, text)
	}
	if text := read_text(join_path(common, ref)); is_commit(text) {
		return branch, text
	}
	packed := read_text(join_path(common, "packed-refs"))
	for line in strings.split_lines_iterator(&packed) {
		if space := strings.index_byte(line, ' '); space > 0 && line[space + 1:] == ref && is_commit(line[:space]) {
			return branch, line[:space]
		}
	}
	return branch, ""
}

read_text :: proc(path: string) -> string {
	data, _, err := fs_read(path)
	return strings.trim_space(string(data)) if err == .None else ""
}

is_full_path :: proc(path: string) -> bool {
	return strings.has_prefix(path, "/") || (len(path) > 1 && path[1] == ':')
}

is_commit :: proc(text: string) -> bool {
	if len(text) != 40 && len(text) != 64 {
		return false
	}
	for c in transmute([]u8)text {
		if !(c >= '0' && c <= '9') && !(c >= 'a' && c <= 'f') {
			return false
		}
	}
	return true
}
