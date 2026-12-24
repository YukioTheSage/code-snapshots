package codelapse

import "core:fmt"
import "core:strings"
import "core:unicode/utf8"

// Unified diffs in the same layout the current CLI prints.

DIFF_CONTEXT :: 4
// Past this many changed lines the middle is shown as replaced as a whole.
MAX_DIFF_STEPS :: 2000

is_text :: proc(data: []u8) -> bool {
	return !strings.contains(string(data), "\x00") && utf8.valid_string(string(data))
}

Edit :: enum u8 {
	Same,
	Delete,
	Insert,
}

Line_Diff :: struct {
	old, new:           []string,
	// The last line has no line break. It differs from one that has.
	old_open, new_open: bool,
	edits:              []Edit,
}

diff_texts :: proc(old, new: string) -> (diff: Line_Diff) {
	split :: proc(text: string) -> []string {
		return strings.split(strings.trim_suffix(text, "\n"), "\n") if text != "" else nil
	}
	diff.old, diff.new = split(old), split(new)
	diff.old_open = old != "" && !strings.has_suffix(old, "\n")
	diff.new_open = new != "" && !strings.has_suffix(new, "\n")
	diff.edits = diff_lines(diff.old, diff.new, diff.old_open, diff.new_open)
	return
}

count_changed_lines :: proc(old, new: string) -> (added, removed: i64) {
	for edit in diff_texts(old, new).edits {
		added += i64(edit == .Insert)
		removed += i64(edit == .Delete)
	}
	return
}

unified_diff :: proc(path, old, new: string) -> string {
	diff := diff_texts(old, new)
	a, b, edits := diff.old, diff.new, diff.edits
	old_open, new_open := diff.old_open, diff.new_open

	out := strings.builder_make()
	fmt.sbprintf(&out, "Index: %s\n", path)
	strings.write_string(&out, "===================================================================\n")
	fmt.sbprintf(&out, "--- %s\n+++ %s\n", path, path)

	i, x, y := 0, 0, 0
	for i < len(edits) {
		if edits[i] == .Same {
			i, x, y = i + 1, x + 1, y + 1
			continue
		}
		lead := min(DIFF_CONTEXT, x)
		for back in 1 ..= lead {
			if i - back < 0 || edits[i - back] != .Same {
				lead = back - 1
				break
			}
		}
		// A hunk ends at a run of unchanged lines too long to bridge.
		end, same := i, 0
		for j := i; j < len(edits) && same <= DIFF_CONTEXT * 2; j += 1 {
			if edits[j] == .Same {
				same += 1
			} else {
				same = 0
				end = j + 1
			}
		}
		stop := min(end + DIFF_CONTEXT, len(edits))
		old_count, new_count := lead, lead
		for edit in edits[i:stop] {
			old_count += int(edit != .Insert)
			new_count += int(edit != .Delete)
		}
		old_start := x - lead + 1 if old_count > 0 else x - lead
		new_start := y - lead + 1 if new_count > 0 else y - lead
		fmt.sbprintf(&out, "@@ -%d,%d +%d,%d @@\n", old_start, old_count, new_start, new_count)
		write_line :: proc(out: ^strings.Builder, mark: u8, lines: []string, i: int, open: bool) {
			strings.write_byte(out, mark)
			strings.write_string(out, lines[i])
			strings.write_byte(out, '\n')
			if open && i == len(lines) - 1 {
				strings.write_string(out, "\\ No newline at end of file\n")
			}
		}
		for k in 0 ..< lead {
			write_line(&out, ' ', a, x - lead + k, false)
		}
		for edit in edits[i:stop] {
			switch edit {
			case .Same:
				write_line(&out, ' ', b, y, new_open)
				x, y = x + 1, y + 1
			case .Delete:
				write_line(&out, '-', a, x, old_open)
				x += 1
			case .Insert:
				write_line(&out, '+', b, y, new_open)
				y += 1
			}
		}
		i = stop
	}
	return strings.to_string(out)
}

// Myers' algorithm on what is left after the common start and end.
diff_lines :: proc(a, b: []string, old_open, new_open: bool) -> []Edit {
	Sides :: struct {
		a, b:               []string,
		old_open, new_open: bool,
	}
	equal :: proc(s: Sides, x, y: int) -> bool {
		x_open := s.old_open && x == len(s.a) - 1
		y_open := s.new_open && y == len(s.b) - 1
		return x_open == y_open && s.a[x] == s.b[y]
	}
	s := Sides{a, b, old_open, new_open}
	start := 0
	for start < min(len(a), len(b)) && equal(s, start, start) {
		start += 1
	}
	tail := 0
	for tail < min(len(a), len(b)) - start && equal(s, len(a) - 1 - tail, len(b) - 1 - tail) {
		tail += 1
	}
	n, m := len(a) - start - tail, len(b) - start - tail

	edits := make([dynamic]Edit, start, start + n + m + tail)
	middle := make([dynamic]Edit)
	limit := min(n + m, MAX_DIFF_STEPS)
	trace := make([dynamic][]i32)
	reach := make([]i32, 2 * limit + 3)
	solved := -1
	search: for d in 0 ..= limit {
		for k := -d; k <= d; k += 2 {
			x: int
			if k == -d || (k != d && reach[limit + k] < reach[limit + k + 2]) {
				x = int(reach[limit + 1 + k + 1])
			} else {
				x = int(reach[limit + 1 + k - 1]) + 1
			}
			y := x - k
			for x < n && y < m && equal(s, start + x, start + y) {
				x, y = x + 1, y + 1
			}
			reach[limit + 1 + k] = i32(x)
			if x >= n && y >= m {
				solved = d
				break search
			}
		}
		saved := make([]i32, 2 * d + 1)
		copy(saved, reach[limit + 1 - d:])
		append(&trace, saved)
	}
	if solved < 0 {
		for _ in 0 ..< n {
			append(&edits, Edit.Delete)
		}
		for _ in 0 ..< m {
			append(&edits, Edit.Insert)
		}
	} else {
		x, y := n, m
		for d := solved; d > 0; d -= 1 {
			before := trace[d - 1]
			at :: proc(before: []i32, k: int) -> int {
				i := k + len(before) / 2
				return int(before[i]) if i >= 0 && i < len(before) else -1
			}
			k := x - y
			down := k == -d || (k != d && at(before, k - 1) < at(before, k + 1))
			from_x := at(before, k + 1) if down else at(before, k - 1)
			from_y := from_x - (k + 1 if down else k - 1)
			for x > from_x && y > from_y && x > (from_x if down else from_x + 1) {
				append(&middle, Edit.Same)
				x, y = x - 1, y - 1
			}
			append(&middle, Edit.Insert if down else Edit.Delete)
			x, y = from_x, from_y
		}
		for _ in 0 ..< x {
			append(&middle, Edit.Same)
		}
		#reverse for edit in middle {
			append(&edits, edit)
		}
	}
	for _ in 0 ..< tail {
		append(&edits, Edit.Same)
	}
	return edits[:]
}
