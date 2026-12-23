// Prototype: create a git worktree by cloning the files of the current one.
//
// git unpacks every file from its object store. This copies the files that are
// already on disk instead, sharing their data where the filesystem allows it,
// and leaves anything it cannot prove unchanged to git.
package worktree_prototype

import "core:fmt"
import "core:mem/virtual"
import "core:os"
import "core:strconv"
import "core:strings"
import "core:sync"
import "core:thread"
import "core:time"

Mode :: enum {
	Auto, // share data where possible, otherwise copy bytes
	Copy, // always copy bytes
}

Options :: struct {
	dest:     string,
	branch:   string,
	mode:     Mode,
	threads:  int,
	includes: [dynamic]string,
}

Task_Kind :: enum {
	File,
	Symlink,
}

Task :: struct {
	rel:   string,
	kind:  Task_Kind,
	entry: int, // index entry, or -1 for an included untracked file
}

// How one file ended up in the new worktree.
Outcome :: enum {
	Cloned,
	Copied,
	Linked,
	Changed, // differs from the index, so git has to write it
	Failed,
}

Job :: struct {
	src_root:    string,
	dst_root:    string,
	tasks:       []Task,
	entries:     []Entry,
	results:     []File_Stat, // parallel to entries
	present:     []bool, // parallel to entries
	index_mtime: Time_Stamp,
	mode:        Mode,
	next:        int,
	no_clone:    bool, // set once the filesystem refuses to clone
	counts:      [Outcome]int,
}

CHUNK :: 32 // neighbouring files share a directory, so hand them out together

main :: proc() {
	arena: virtual.Arena
	if virtual.arena_init_growing(&arena) != nil {
		fail("out of memory")
	}
	context.allocator = virtual.arena_allocator(&arena)

	options := parse_args(os.args[1:])
	add(options)
}

fail :: proc(format: string, args: ..any) -> ! {
	fmt.eprint("error: ")
	fmt.eprintfln(format, ..args)
	os.exit(1)
}

parse_args :: proc(args: []string) -> (o: Options) {
	o.threads = os.get_processor_core_count()
	usage :: "usage: wt add <dest> [-b <branch>] [--mode auto|copy] [--threads <n>] [--include <path>]..."
	if len(args) < 2 || args[0] != "add" {
		fail(usage)
	}
	o.dest = args[1]
	for i := 2; i < len(args); i += 2 {
		if i + 1 >= len(args) {
			fail(usage)
		}
		value := args[i + 1]
		switch args[i] {
		case "-b":
			o.branch = value
		case "--mode":
			switch value {
			case "auto":
				o.mode = .Auto
			case "copy":
				o.mode = .Copy
			case:
				fail(usage)
			}
		case "--threads":
			n, ok := strconv.parse_int(value)
			if !ok || n < 1 || n > 256 {
				fail("--threads must be between 1 and 256")
			}
			o.threads = n
		case "--include":
			append(&o.includes, checked_include(value))
		case:
			fail(usage)
		}
	}
	return
}

// Included paths must stay inside the worktree and outside .git.
checked_include :: proc(path: string) -> string {
	clean, _ := strings.replace_all(path, "\\", "/")
	clean = strings.trim_suffix(clean, "/")
	if clean == "" || os.is_absolute_path(path) || strings.contains(clean, ":") {
		fail("--include needs a path relative to the repository root: %s", path)
	}
	for part in strings.split(clean, "/") {
		if part == "" || part == "." || part == ".." || strings.equal_fold(part, ".git") {
			fail("--include needs a plain path inside the repository: %s", path)
		}
	}
	return clean
}

add :: proc(o: Options) {
	start := time.tick_now()

	root, root_err := os.get_working_directory(context.allocator)
	if root_err != nil {
		fail("cannot read the current directory: %v", root_err)
	}
	git_dir := find_git_dir(root)

	// Ask git two things while we read the index: create the worktree's
	// metadata, and say whether anything is staged.
	command := make([dynamic]string)
	append(&command, "git", "worktree", "add", "--quiet", "--no-checkout")
	if o.branch != "" {
		append(&command, "-b", o.branch)
	} else {
		append(&command, "--detach")
	}
	append(&command, o.dest)
	add_process := start_git(root, command[:])
	staged_process := start_git(root, {"git", "diff-index", "--cached", "--quiet", "HEAD", "--"})

	index_path := join(git_dir, "index")
	index, index_ok := read_index(git_dir, index_path)
	index_mtime, _ := path_mtime(index_path)
	parse_ms := lap(&start)

	if wait_git(add_process) != 0 {
		_ = wait_git(staged_process)
		os.exit(1)
	}
	dest, dest_err := os.get_absolute_path(o.dest, context.allocator)
	if dest_err != nil {
		fail("cannot resolve %s: %v", o.dest, dest_err)
	}
	git_ms := lap(&start)

	tasks := make([dynamic]Task, 0, len(index.entries))
	if index_ok {
		make_tracked_dirs(dest, index.entries)
		for e, i in index.entries {
			switch e.mode {
			case MODE_FILE, MODE_EXEC:
				append(&tasks, Task{e.path, .File, i})
			case MODE_LINK:
				append(&tasks, Task{e.path, .Symlink, i})
			}
		}
	}
	for include in o.includes {
		if index_ok && is_tracked(index.entries, include) {
			fail("--include is for untracked paths, and git tracks files in %s", include)
		}
		collect_include(root, dest, include, &tasks)
	}
	dirs_ms := lap(&start)

	job := Job {
		src_root    = root,
		dst_root    = dest,
		tasks       = tasks[:],
		entries     = index.entries,
		results     = make([]File_Stat, len(index.entries)),
		present     = make([]bool, len(index.entries)),
		index_mtime = index_mtime,
		mode        = o.mode,
	}
	run_job(&job, o.threads)
	files_ms := lap(&start)

	if index_ok {
		if err := write_index(&index, job.results, job.present, worktree_git_dir(dest)); err != nil {
			fail("cannot write the new index: %v", err)
		}
	}
	index_ms := lap(&start)

	// git writes whatever we could not vouch for. This is also the whole
	// checkout when the index uses a feature we do not read.
	staged := wait_git(staged_process) != 0
	fallback := !index_ok || staged || job.counts[.Changed] > 0
	if fallback {
		if wait_git(start_git(dest, {"git", "reset", "--hard", "--quiet"})) != 0 {
			fail("git could not finish the checkout in %s", dest)
		}
	}
	fallback_ms := lap(&start)

	fmt.printfln(
		`{{"cloned":%d,"copied":%d,"symlinks":%d,"left_to_git":%d,"failed":%d,"git_fallback":%v,"ms":{{"read_index":%.2f,"git_metadata":%.2f,"directories":%.2f,"files":%.2f,"write_index":%.2f,"finish":%.2f}}}}`,
		job.counts[.Cloned], job.counts[.Copied], job.counts[.Linked],
		job.counts[.Changed], job.counts[.Failed], fallback,
		parse_ms, git_ms, dirs_ms, files_ms, index_ms, fallback_ms,
	)
	if job.counts[.Failed] > 0 {
		os.exit(1)
	}
}

lap :: proc(from: ^time.Tick) -> f64 {
	now := time.tick_now()
	ms := time.duration_milliseconds(time.tick_diff(from^, now))
	from^ = now
	return ms
}

join :: proc(a, b: string) -> string {
	return strings.concatenate({a, "/", b})
}

start_git :: proc(dir: string, command: []string) -> os.Process {
	p, err := os.process_start({working_dir = dir, command = command, stderr = os.stderr})
	if err != nil {
		fail("cannot start git: %v", err)
	}
	return p
}

wait_git :: proc(p: os.Process) -> int {
	state, err := os.process_wait(p)
	if err != nil {
		fail("cannot wait for git: %v", err)
	}
	return state.exit_code
}

// The git directory of the worktree at root: .git itself, or where it points.
find_git_dir :: proc(root: string) -> string {
	dot_git := join(root, ".git")
	if os.is_dir(dot_git) {
		return dot_git
	}
	if !os.exists(dot_git) {
		fail("run this from the top directory of a git worktree")
	}
	return worktree_git_dir(root)
}

worktree_git_dir :: proc(root: string) -> string {
	data, err := os.read_entire_file(join(root, ".git"), context.allocator)
	text := strings.trim_space(string(data))
	if err != nil || !strings.has_prefix(text, "gitdir: ") {
		fail("cannot read %s/.git", root)
	}
	path := text[len("gitdir: "):]
	return path if os.is_absolute_path(path) else join(root, path)
}

// Entries are sorted, so a directory is new exactly when the previous path
// does not share it.
make_tracked_dirs :: proc(dest: string, entries: []Entry) {
	previous := ""
	for e in entries {
		common := 0
		for common < min(len(previous), len(e.path)) && previous[common] == e.path[common] {
			common += 1
		}
		for i in common ..< len(e.path) {
			if e.path[i] == '/' {
				make_dir(dest, e.path[:i])
			}
		}
		if e.mode == MODE_GITLINK {
			make_dir(dest, e.path)
		}
		previous = e.path
	}
}

is_tracked :: proc(entries: []Entry, path: string) -> bool {
	prefix := strings.concatenate({path, "/"})
	for e in entries {
		if e.path == path || strings.has_prefix(e.path, prefix) {
			return true
		}
	}
	return false
}

collect_include :: proc(root, dest, include: string, tasks: ^[dynamic]Task) {
	for c, i in include {
		if c == '/' {
			make_dir(dest, include[:i])
		}
	}
	if !os.is_dir(join(root, include)) {
		if !os.exists(join(root, include)) {
			fail("--include path does not exist: %s", include)
		}
		append(tasks, Task{include, .File, -1})
		return
	}
	make_dir(dest, include)
	pending := make([dynamic]string)
	append(&pending, include)
	for len(pending) > 0 {
		dir := pop(&pending)
		for item in list_dir(root, dir) {
			rel := join(dir, item.name)
			switch item.kind {
			case .Directory:
				make_dir(dest, rel)
				append(&pending, rel)
			case .File:
				append(tasks, Task{rel, .File, -1})
			case .Symlink:
				append(tasks, Task{rel, .Symlink, -1})
			}
		}
	}
}

run_job :: proc(job: ^Job, threads: int) {
	workers := make([]^thread.Thread, threads - 1)
	for &w in workers {
		w = thread.create_and_start_with_poly_data(job, work)
	}
	work(job)
	thread.join_multiple(..workers)
	for w in workers {
		thread.destroy(w)
	}
}

work :: proc(job: ^Job) {
	buffer := make([]u8, 256 * 1024, context.temp_allocator)
	counts: [Outcome]int
	for {
		first := sync.atomic_add(&job.next, CHUNK)
		if first >= len(job.tasks) {
			break
		}
		for task in job.tasks[first:min(first + CHUNK, len(job.tasks))] {
			counts[place(job, task, buffer)] += 1
		}
	}
	for n, outcome in counts {
		sync.atomic_add(&job.counts[outcome], n)
	}
}

place :: proc(job: ^Job, task: Task, buffer: []u8) -> Outcome {
	tracked := task.entry >= 0
	expected: ^File_Stat
	if tracked {
		expected = &job.entries[task.entry].stat
		// git's own rule: a file touched as late as the index may have
		// changed since without its timestamp showing it.
		if !stamp_less(expected.mtime, job.index_mtime) {
			return .Changed
		}
	}
	try_clone := job.mode == .Auto && !sync.atomic_load(&job.no_clone)
	outcome, stat := place_file(job.src_root, job.dst_root, task.rel, task.kind, expected, try_clone, buffer)
	if try_clone && outcome == .Copied && stat.size > 0 {
		sync.atomic_store(&job.no_clone, true)
	}
	if tracked && (outcome == .Cloned || outcome == .Copied || outcome == .Linked) {
		job.results[task.entry] = stat
		job.present[task.entry] = true
	}
	if outcome == .Failed {
		fmt.eprintfln("error: could not copy %s", task.rel)
	}
	return outcome
}

stamp_less :: proc(a, b: Time_Stamp) -> bool {
	return a.sec < b.sec || (a.sec == b.sec && a.nsec < b.nsec)
}
