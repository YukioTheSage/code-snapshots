package codelapse

import "base:runtime"
import "core:crypto"
import "core:fmt"
import vmem "core:mem/virtual"
import "core:os"
import "core:strconv"
import "core:sync"
import "core:thread"
import "core:time"

// Every step that can fail returns one of these; nil means it worked.
Error :: union {
	string,
}

errorf :: proc(format: string, args: ..any) -> Error {
	return fmt.aprintf(format, ..args)
}

warn :: proc(format: string, args: ..any) {
	if !options.silent {
		fmt.eprintfln(format, ..args)
	}
}

// Experiment only: knobs read from the environment.
tune_sync := 1 // 0 none, 1 batch, 2 full
tune_threads := 0
tune_reopen := false
tune_time := false
tune_from: time.Tick

load_tuning :: proc() {
	tune_from = time.tick_now()
	tune_sync, _ = strconv.parse_int(os.get_env("CL_SYNC", context.allocator))
	tune_threads, _ = strconv.parse_int(os.get_env("CL_THREADS", context.allocator))
	tune_reopen = os.get_env("CL_REOPEN", context.allocator) == "1"
	tune_time = os.get_env("CL_TIME", context.allocator) == "1"
}

lap :: proc(what: string) {
	if tune_time {
		fmt.eprintfln("%s %.1f", what, time.duration_milliseconds(time.tick_since(tune_from)))
		tune_from = time.tick_now()
	}
}

random_bytes :: proc(bytes: []u8) {
	crypto.rand_bytes(bytes)
}

hex_text :: proc(bytes: []u8, allocator := context.allocator) -> string {
	digits := "0123456789abcdef"
	text := make([]u8, len(bytes) * 2, allocator)
	for b, i in bytes {
		text[i * 2] = digits[b >> 4]
		text[i * 2 + 1] = digits[b & 15]
	}
	return string(text)
}

hash_from_hex :: proc(text: string) -> (hash: Hash, ok: bool) {
	if len(text) != 64 {
		return
	}
	for &b, i in hash {
		value := strconv.parse_u64_of_base(text[i * 2:i * 2 + 2], 16) or_return
		b = u8(value)
	}
	return hash, true
}

// Crash tests build with -define:CODELAPSE_TEST=true. The program then stops
// dead at the Nth crash point, or reports an error there, to prove that the
// next command can recover. Normal builds contain none of this.
CODELAPSE_TEST :: #config(CODELAPSE_TEST, false)

when CODELAPSE_TEST {
	crash_at := -1
	fail_at := -1
	crash_step := 0

	load_crash_settings :: proc() {
		read :: proc(name: string) -> int {
			value, _ := strconv.parse_int(os.get_env(name, context.allocator))
			return value - 1
		}
		crash_at = read("CODELAPSE_CRASH_AT")
		fail_at = read("CODELAPSE_FAIL_AT")
	}

	crash_point :: proc() {
		if sync.atomic_add(&crash_step, 1) == crash_at {
			exit_now(99)
		}
	}

	fail_step := 0

	fail_point :: proc() -> bool {
		return sync.atomic_add(&fail_step, 1) == fail_at
	}
} else {
	load_crash_settings :: proc() {}
	crash_point :: #force_inline proc() {}
	fail_point :: #force_inline proc() -> bool {return false}
}

// Runs work(data, i) for every i below count, on several threads when there is
// enough to do. Each thread has its own temporary allocator, emptied after
// every item, and takes large buffers from the normal heap. each_thread is how
// many items make another thread worth starting.
run_parallel :: proc(count: int, data: $T, work: proc(data: T, i: int), each_thread := 4, most := 8) {
	Shared :: struct {
		next:  int,
		count: int,
		data:  T,
		work:  proc(data: T, i: int),
	}
	loop :: proc(shared: ^Shared) {
		for {
			i := sync.atomic_add(&shared.next, 1)
			if i >= shared.count {
				return
			}
			shared.work(shared.data, i)
			free_all(context.temp_allocator)
		}
	}
	shared := Shared{0, count, data, work}
	worker_count := min(os.get_processor_core_count() if most <= 8 else most, most, count / each_thread, 64)
	workers: [64]^thread.Thread
	for i in 1 ..< worker_count {
		workers[i] = thread.create_and_start_with_poly_data(&shared, loop)
	}
	{
		context = runtime.default_context()
		if worker_count <= 1 {
			loop(&shared)
		} else {
			// The calling thread's temporary memory may be in use.
			own := thread.create_and_start_with_poly_data(&shared, loop)
			thread.join(own)
			thread.destroy(own)
		}
	}
	for worker in workers {
		if worker != nil {
			thread.join(worker)
			thread.destroy(worker)
		}
	}
}

// Works through a tree of folders on several threads. work(data, task, found)
// handles one folder and adds the folders inside it to found. What it allocates
// stays valid until the program ends.
run_tree :: proc(first: []$T, data: $D, thread_count: int, work: proc(data: D, task: T, found: ^[dynamic]T)) {
	Shared :: struct {
		mutex:   sync.Mutex,
		wake:    sync.Cond,
		queue:   [dynamic]T,
		pending: int,
		data:    D,
		work:    proc(data: D, task: T, found: ^[dynamic]T),
	}
	loop :: proc(shared: ^Shared) {
		arena := new(vmem.Arena)
		if vmem.arena_init_growing(arena) == nil {
			context.allocator = vmem.arena_allocator(arena)
		}
		found := make([dynamic]T)
		sync.guard(&shared.mutex)
		for {
			for len(shared.queue) == 0 && shared.pending > 0 {
				sync.cond_wait(&shared.wake, &shared.mutex)
			}
			if shared.pending == 0 {
				sync.cond_broadcast(&shared.wake)
				return
			}
			task := pop(&shared.queue)
			sync.unlock(&shared.mutex)
			clear(&found)
			shared.work(shared.data, task, &found)
			free_all(context.temp_allocator)
			sync.lock(&shared.mutex)
			append(&shared.queue, ..found[:])
			shared.pending += len(found) - 1
			if len(found) > 1 {
				sync.cond_broadcast(&shared.wake)
			}
		}
	}
	if len(first) == 0 {
		return
	}
	shared := Shared {
		pending = len(first),
		data    = data,
		work    = work,
	}
	append(&shared.queue, ..first)
	threads := make([]^thread.Thread, thread_count)
	for &t in threads {
		t = thread.create_and_start_with_poly_data(&shared, loop)
	}
	for t in threads {
		thread.join(t)
		thread.destroy(t)
	}
	delete(shared.queue)
}
