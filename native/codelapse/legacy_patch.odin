package codelapse

import "core:strconv"
import "core:strings"

// Differences stored by older versions, made and read back with the jsdiff
// library. They are correct, but reading them back was not always: a missing
// newline at the end of a file, or a form feed in it, could come back wrong.
// The next difference was then made against that wrong text. So there are two
// ways to read one here: what the file really held, and what the older version
// took it for.

// Gives the text the difference was made from. It has to fit exactly: every
// line it mentions must be where it says. Lines end at "\n" only, as they did
// when it was made. The "\ No newline" notes can be in the wrong place. Only
// one after the last line can be relied on, and one is enough.
apply_patch :: proc(base, patch: string) -> (text: string, ok: bool) {
	next_line :: proc(rest: ^string) -> string {
		end := strings.index_byte(rest^, '\n')
		line := rest[:end + 1] if end >= 0 else rest^
		rest^ = rest[len(line):]
		return line
	}
	out := strings.builder_make(0, len(base) + len(patch))
	defer if !ok {
		strings.builder_destroy(&out)
	}
	old, rest := base, patch
	at := 1
	cut_newline := false
	for len(rest) > 0 {
		line := next_line(&rest)
		if !strings.has_prefix(line, "@@ -") {
			continue
		}
		numbers := line[len("@@ -"):]
		start, old_count := read_range(&numbers) or_return
		if !strings.has_prefix(numbers, " +") {
			return
		}
		numbers = numbers[2:]
		_, new_count := read_range(&numbers) or_return
		if old_count == 0 {
			start += 1
		}
		if start < at {
			return
		}
		for ; at < start; at += 1 {
			if len(old) == 0 {
				return
			}
			strings.write_string(&out, next_line(&old))
		}
		cut_newline = false
		last: u8
		for old_count > 0 || new_count > 0 {
			if len(rest) == 0 {
				return
			}
			line = next_line(&rest)
			mark, body := line[0], line[1:]
			switch mark {
			case ' ', '-', '\n':
				if mark == '\n' {
					body = line
				}
				if len(old) == 0 {
					return
				}
				own := next_line(&old)
				if strings.trim_suffix(own, "\n") != strings.trim_suffix(body, "\n") {
					return
				}
				at += 1
				old_count -= 1
				if mark != '-' {
					new_count -= 1
					strings.write_string(&out, own)
				}
			case '+':
				if done := strings.to_string(out); done != "" && !strings.has_suffix(done, "\n") {
					strings.write_byte(&out, '\n')
				}
				strings.write_string(&out, strings.trim_suffix(body, "\n"))
				strings.write_byte(&out, '\n')
				new_count -= 1
			case '\\':
				continue
			case:
				return
			}
			last = mark
		}
		if old_count < 0 || new_count < 0 {
			return
		}
		cut_newline = last == '+' && strings.has_prefix(rest, "\\")
	}
	strings.write_string(&out, old)
	text = strings.to_string(out)
	if cut_newline {
		text = strings.trim_suffix(text, "\n")
	}
	return text, true
}

// Whether the older version may have read this back wrong.
may_be_misread :: proc(base, patch: string) -> bool {
	return strings.contains(patch, "\n\\") || strings.contains_any(base, "\r\v\f\u0085") || strings.contains_any(patch, "\r\v\f\u0085")
}

@(private = "file")
Old_Hunk :: struct {
	old_start, old_lines, new_lines: int,
	lines:                           []string,
	ends:                            []string,
	offset:                          int,
}

// Follows applyPatch and parsePatch of jsdiff 5.2 step by step, mistakes
// included. ok is false where they gave no text.
apply_patch_as_before :: proc(base, patch: string) -> (text: string, ok: bool) {
	hunks := read_hunks(patch) or_return
	lines, ends := split_as_before(base)

	fits :: proc(hunk: Old_Hunk, lines: []string, at: int) -> bool {
		at := at
		for line in hunk.lines {
			if line == "" || line[0] == ' ' || line[0] == '-' {
				if at < 0 || at >= len(lines) || lines[at] != line[min(1, len(line)):] {
					return false
				}
				at += 1
			}
		}
		return true
	}
	// As in Array.splice, a place below 0 counts from the end.
	place :: proc(at, length: int) -> int {
		return max(at + length, 0) if at < 0 else min(at, length)
	}
	first, offset := 0, 0
	for &hunk in hunks {
		last := len(lines) - hunk.old_lines
		start := offset + hunk.old_start - 1
		shift := 0
		if !fits(hunk, lines[:], start) {
			search: for away := 1;; away += 1 {
				after, before := start + away <= last, start - away >= first
				switch {
				case after && fits(hunk, lines[:], start + away):
					shift = away
					break search
				case before && fits(hunk, lines[:], start - away):
					shift = -away
					break search
				case !after && !before:
					return
				}
			}
		}
		offset += shift
		hunk.offset = offset
		first = offset + hunk.old_start + hunk.old_lines
	}

	cut_newline, add_newline := false, false
	grown := 0
	for hunk in hunks {
		at := hunk.old_start + hunk.offset + grown - 1
		grown += hunk.new_lines - hunk.old_lines
		for line, i in hunk.lines {
			switch line[0] if line != "" else ' ' {
			case ' ':
				at += 1
			case '-':
				if spot := place(at, len(lines)); spot < len(lines) {
					ordered_remove(&lines, spot)
				}
				if spot := place(at, len(ends)); spot < len(ends) {
					ordered_remove(&ends, spot)
				}
			case '+':
				inject_at(&lines, place(at, len(lines)), line[1:])
				inject_at(&ends, place(at, len(ends)), hunk.ends[i])
				at += 1
			case '\\':
				before := hunk.lines[i - 1] if i > 0 else ""
				cut_newline ||= strings.has_prefix(before, "+")
				add_newline ||= strings.has_prefix(before, "-")
			}
		}
	}
	if cut_newline {
		for len(lines) > 0 && lines[len(lines) - 1] == "" {
			pop(&lines)
			pop_safe(&ends)
		}
		if len(lines) == 0 {
			return
		}
	} else if add_newline {
		append(&lines, "")
		append(&ends, "\n")
	}
	out := strings.builder_make(0, len(base) + len(patch))
	for line, i in lines {
		strings.write_string(&out, line)
		if i < len(lines) - 1 {
			strings.write_string(&out, ends[i] if i < len(ends) else "undefined")
		}
	}
	return strings.to_string(out), true
}

@(private = "file")
split_as_before :: proc(text: string) -> (lines, ends: [dynamic]string) {
	start := 0
	for i := 0; i < len(text); i += 1 {
		width := 0
		switch text[i] {
		case '\n', '\v', '\f':
			width = 1
		case '\r':
			width = 2 if i + 1 < len(text) && text[i + 1] == '\n' else 1
		case 0xc2:
			width = 2 if i + 1 < len(text) && text[i + 1] == 0x85 else 0
		}
		if width > 0 {
			append(&lines, text[start:i])
			append(&ends, text[i:i + width])
			start = i + width
			i = start - 1
		}
	}
	append(&lines, text[start:])
	return
}

@(private = "file")
read_hunks :: proc(patch: string) -> (hunks: [dynamic]Old_Hunk, ok: bool) {
	starts_with :: proc(line: string, words: []string) -> bool {
		for word in words {
			if strings.has_prefix(line, word) && len(line) > len(word) && (line[len(word)] == ' ' || line[len(word)] == '\t') {
				return true
			}
		}
		return false
	}
	lines, ends := split_as_before(patch)
	defer delete(ends)
	i := 0
	for i < len(lines) && !starts_with(lines[i], {"---", "+++", "@@"}) {
		i += 1
	}
	for _ in 0 ..< 2 {
		if i < len(lines) && starts_with(lines[i], {"---", "+++"}) {
			i += 1
		}
	}
	for i < len(lines) && !starts_with(lines[i], {"Index:", "diff", "---", "+++"}) {
		if !strings.has_prefix(lines[i], "@@") {
			i += 1
			continue
		}
		hunk: Old_Hunk
		numbers := strings.trim_prefix(lines[i], "@@ -")
		hunk.old_start, hunk.old_lines = read_range(&numbers) or_return
		numbers = strings.trim_prefix(numbers, " +")
		_, hunk.new_lines = read_range(&numbers) or_return
		if hunk.old_lines == 0 {
			hunk.old_start += 1
		}
		i += 1
		body, body_ends: [dynamic]string
		added, removed := 0, 0
		read: for ; i < len(lines); i += 1 {
			line := lines[i]
			if strings.has_prefix(line, "--- ") && i + 2 < len(lines) && strings.has_prefix(lines[i + 1], "+++ ") && strings.has_prefix(lines[i + 2], "@@") {
				break
			}
			mark: u8 = 0
			if line != "" {
				mark = line[0]
			} else if i != len(lines) - 1 {
				mark = ' '
			}
			switch mark {
			case '+':
				added += 1
			case '-':
				removed += 1
			case ' ':
				added += 1
				removed += 1
			case '\\':
			case:
				break read
			}
			append(&body, line)
			append(&body_ends, ends[i] if i < len(ends) else "\n")
		}
		if added == 0 && hunk.new_lines == 1 {
			hunk.new_lines = 0
		}
		if removed == 0 && hunk.old_lines == 1 {
			hunk.old_lines = 0
		}
		hunk.lines, hunk.ends = body[:], body_ends[:]
		append(&hunks, hunk)
	}
	return hunks, true
}

// "12,3", or "12" for one line.
@(private = "file")
read_range :: proc(text: ^string) -> (start, count: int, ok: bool) {
	used: int
	start, _ = strconv.parse_int(text^, 10, &used)
	text^ = text[used:]
	count = 1
	if used > 0 && strings.has_prefix(text^, ",") {
		count, _ = strconv.parse_int(text[1:], 10, &used)
		text^ = text[1 + used:]
	}
	return start, count, used > 0 && start >= 0 && count >= 0
}
