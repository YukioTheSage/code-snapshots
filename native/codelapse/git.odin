package codelapse

import "core:os"
import "core:strings"
import "core:thread"

// The folder of the repository the workspace is in, and its .git folder.
find_repository :: proc(workspace: string) -> (top, git_dir: string) {
	for dir := workspace;; dir = parent_path(dir) {
		path := join_path(dir, ".git")
		stat, err := fs_stat(path)
		if err == .None && stat.kind == .Dir {
			return dir, path
		}
		if err == .None && stat.kind == .File {
			// A linked worktree or submodule names the real folder.
			text := read_text(path)
			if !strings.has_prefix(text, "gitdir: ") {
				return
			}
			path = text[len("gitdir: "):]
			return dir, path if is_full_path(path) else join_path(dir, path)
		}
		if dir == "" || parent_path(dir) == dir {
			return
		}
	}
}

// Reads the branch and commit straight from the .git folder, so git does not
// have to be installed or started.
read_git_head :: proc(workspace: string) -> (branch, commit: string) {
	_, git_dir := find_repository(workspace)
	if git_dir == "" {
		return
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

// ---- Running git ----

Git_Run :: struct {
	name:    string,
	process: os.Process,
	input:   []u8,
	stdin:   ^os.File,
	stdout:  Git_Output,
	stderr:  Git_Output,
	threads: [3]^thread.Thread,
	err:     Error,
}

Git_Output :: struct {
	file: ^os.File,
	data: [dynamic]u8,
}

// Only from PATH and never from the workspace, which may hold a git.exe that
// somebody else put there.
find_git :: proc() -> (path: string, ok: bool) {
	name := "/git.exe" when ODIN_OS == .Windows else "/git"
	list := os.get_env("PATH", context.allocator)
	for folder in strings.split(list, ";" when ODIN_OS == .Windows else ":") {
		if !os.is_absolute_path(folder) {
			continue
		}
		full := strings.concatenate({folder, name})
		if stat, err := fs_stat(full); err == .None && stat.kind == .File {
			return full, true
		}
	}
	return
}

// Starts git without waiting for it, so that several questions can be asked at
// once. Each needs a finish_git.
start_git :: proc(folder: string, args: []string, input: []u8 = nil, settings: []string = nil) -> (run: ^Git_Run) {
	run = new(Git_Run)
	run.name = args[0]
	run.input = input
	git, found := find_git()
	if !found {
		run.err = "git is not available: it is not in PATH"
		return
	}
	command := make([dynamic]string)
	append(&command, git)
	append(&command, ..args)
	env, _ := os.environ(context.allocator)
	all := make([dynamic]string)
	append(&all, ..env)
	// Looking at a repository must not lock it.
	append(&all, "GIT_OPTIONAL_LOCKS=0")
	append(&all, ..settings)

	desc := os.Process_Desc {
		working_dir = folder,
		command     = command[:],
		env         = all[:],
	}
	err: os.Error
	run.stdout.file, desc.stdout, err = os.pipe()
	if err == nil {
		run.stderr.file, desc.stderr, err = os.pipe()
	}
	if err == nil && input != nil {
		desc.stdin, run.stdin, err = os.pipe()
	}
	if err == nil {
		run.process, err = os.process_start(desc)
	}
	// git has its own copies of these ends.
	for file in ([?]^os.File{desc.stdin, desc.stdout, desc.stderr}) {
		if file != nil {
			os.close(file)
		}
	}
	if err != nil {
		run.err = errorf("git is not available: %v", err)
		return
	}
	run.threads[0] = thread.create_and_start_with_poly_data(&run.stdout, read_all_output)
	run.threads[1] = thread.create_and_start_with_poly_data(&run.stderr, read_all_output)
	if input != nil {
		survive_closed_pipes()
		run.threads[2] = thread.create_and_start_with_poly_data(run, proc(run: ^Git_Run) {
			rest := run.input
			for len(rest) > 0 {
				n, err := os.write(run.stdin, rest)
				if err != nil || n <= 0 {
					break
				}
				rest = rest[n:]
			}
			os.close(run.stdin)
		})
	}
	return
}

read_all_output :: proc(output: ^Git_Output) {
	STEP :: 64 * 1024
	for {
		size := len(output.data)
		reserve(&output.data, max(size + STEP, size * 2) if cap(output.data) - size < STEP else cap(output.data))
		resize(&output.data, cap(output.data))
		n, err := os.read(output.file, output.data[size:])
		resize(&output.data, size + max(n, 0))
		if err != nil || n <= 0 {
			return
		}
	}
}

finish_git :: proc(run: ^Git_Run) -> (out: string, err: Error) {
	for t in run.threads {
		if t != nil {
			thread.join(t)
			thread.destroy(t)
		}
	}
	for file in ([?]^os.File{run.stdout.file, run.stderr.file}) {
		if file != nil {
			os.close(file)
		}
	}
	if run.err != nil {
		return "", run.err
	}
	state, wait_err := os.process_wait(run.process)
	if wait_err != nil {
		return "", errorf("git %s: %v", run.name, wait_err)
	}
	if state.exit_code != 0 {
		reason := strings.trim_space(string(run.stderr.data[:]))
		if reason == "" {
			reason = strings.trim_space(string(run.stdout.data[:]))
		}
		return "", errorf("git %s failed: %s", run.name, reason if reason != "" else "no reason given")
	}
	return string(run.stdout.data[:]), nil
}

run_git :: proc(folder: string, args: []string, input: []u8 = nil, settings: []string = nil) -> (out: string, err: Error) {
	return finish_git(start_git(folder, args, input, settings))
}

// ---- What git says about the workspace ----

Git_Change :: struct {
	path:   string,
	from:   string,
	status: string,
	staged: bool,
}

Git_Status :: struct {
	branch:   string,
	commit:   string,
	upstream: string,
	changes:  [dynamic]Git_Change,
}

STATUS_ARGS := []string{"status", "--porcelain=v2", "--branch", "-z"}

parse_status :: proc(text: string) -> (status: Git_Status) {
	rest := text
	skip_words :: proc(line: string, count: int) -> string {
		line := line
		for _ in 0 ..< count {
			line = line[strings.index_byte(line, ' ') + 1:]
		}
		return line
	}
	for line in strings.split_iterator(&rest, "\x00") {
		if len(line) < 3 {
			continue
		}
		if value := strings.trim_prefix(line, "# branch.head "); value != line {
			status.branch = "HEAD" if value == "(detached)" else value
		} else if value = strings.trim_prefix(line, "# branch.oid "); value != line {
			status.commit = value if is_commit(value) else ""
		} else if value = strings.trim_prefix(line, "# branch.upstream "); value != line {
			status.upstream = value
		}
		change: Git_Change
		letters := line[2:min(4, len(line))]
		switch line[0] {
		case '1':
			change.path = skip_words(line, 8)
			change.status = "modified"
			if strings.contains(letters, "D") {
				change.status = "deleted"
			} else if strings.contains(letters, "A") {
				change.status = "added"
			}
			change.staged = letters[0] != '.'
		case '2':
			change.path = skip_words(line, 9)
			change.from, _ = strings.split_iterator(&rest, "\x00")
			change.status = "renamed" if strings.contains(letters, "R") else "copied"
			change.staged = letters[0] != '.'
		case 'u':
			change.path = skip_words(line, 10)
			change.status = "conflicted"
			change.staged = true
		case '?':
			change.path = line[2:]
			change.status = "untracked"
		case:
			continue
		}
		append(&status.changes, change)
	}
	return
}

// The workspace seen from the top of the repository: "" or "sub/folder/".
repository_prefix :: proc(workspace: string) -> (prefix: string, err: Error) {
	top, git_dir := find_repository(workspace)
	if git_dir == "" {
		return "", "Not a Git repository"
	}
	if len(top) == len(workspace) {
		return "", nil
	}
	return strings.concatenate({workspace[len(top) + 1:], "/"}), nil
}
