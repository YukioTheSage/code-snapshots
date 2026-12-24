package codelapse

import "core:strings"
import "core:unicode/utf16"
import "core:unicode/utf8"

// Reads JSON that people or older versions wrote: settings and old snapshots.
// Keys keep their order and numbers their spelling, so a file can be written
// back with only one thing changed.

Json_Kind :: enum u8 {
	Null,
	False,
	True,
	Number,
	Text,
	List,
	Object,
}

Json_Value :: struct {
	kind:  Json_Kind,
	// The text itself, or the number as it was written.
	text:  string,
	items: []Json_Value,
	// One for each item of an object.
	names: []string,
}

Json_Reader :: struct {
	text:  string,
	at:    int,
	depth: int,
}

// Text without escapes is not copied, so what comes back needs `text` to stay.
json_parse :: proc(text: string, allocator := context.allocator) -> (value: Json_Value, err: Error) {
	context.allocator = allocator
	r := Json_Reader {
		text = strings.trim_prefix(text, "\ufeff"),
	}
	ok: bool
	value, ok = read_value(&r)
	json_space(&r)
	if !ok || r.at < len(r.text) {
		line := 1 + strings.count(r.text[:min(r.at, len(r.text))], "\n")
		return {}, errorf("not valid JSON at line %d", line)
	}
	return value, nil
}

// The last one counts when a name is there twice, as in JavaScript.
json_get :: proc(value: Json_Value, name: string) -> (item: Json_Value, found: bool) {
	#reverse for own, i in value.names {
		if own == name {
			return value.items[i], true
		}
	}
	return {}, false
}

json_get_text :: proc(value: Json_Value, name: string) -> string {
	item, _ := json_get(value, name)
	return item.text if item.kind == .Text else ""
}

@(private = "file")
json_space :: proc(r: ^Json_Reader) {
	for r.at < len(r.text) {
		switch r.text[r.at] {
		case ' ', '\t', '\n', '\r':
			r.at += 1
		case:
			return
		}
	}
}

@(private = "file")
take :: proc(r: ^Json_Reader, c: u8) -> bool {
	if r.at < len(r.text) && r.text[r.at] == c {
		r.at += 1
		return true
	}
	return false
}

@(private = "file")
read_value :: proc(r: ^Json_Reader) -> (value: Json_Value, ok: bool) {
	MAX_DEPTH :: 200
	json_space(r)
	if r.at >= len(r.text) || r.depth > MAX_DEPTH {
		return
	}
	r.depth += 1
	defer r.depth -= 1
	switch r.text[r.at] {
	case '"':
		value.kind = .Text
		value.text = read_string(r) or_return
		return value, true
	case '[':
		r.at += 1
		items := make([dynamic]Json_Value)
		json_space(r)
		if !take(r, ']') {
			for {
				append(&items, read_value(r) or_return)
				json_space(r)
				if take(r, ']') {
					break
				}
				take(r, ',') or_return
			}
		}
		return {kind = .List, items = items[:]}, true
	case '{':
		r.at += 1
		items := make([dynamic]Json_Value)
		names := make([dynamic]string)
		json_space(r)
		if !take(r, '}') {
			for {
				json_space(r)
				append(&names, read_string(r) or_return)
				json_space(r)
				take(r, ':') or_return
				append(&items, read_value(r) or_return)
				json_space(r)
				if take(r, '}') {
					break
				}
				take(r, ',') or_return
			}
		}
		return {kind = .Object, items = items[:], names = names[:]}, true
	case '-', '0' ..= '9':
		return read_number(r)
	}
	words := [?]struct {
		text: string,
		kind: Json_Kind,
	}{{"null", .Null}, {"false", .False}, {"true", .True}}
	for word in words {
		if strings.has_prefix(r.text[r.at:], word.text) {
			r.at += len(word.text)
			return {kind = word.kind}, true
		}
	}
	return
}

@(private = "file")
read_number :: proc(r: ^Json_Reader) -> (value: Json_Value, ok: bool) {
	digits :: proc(r: ^Json_Reader) -> bool {
		start := r.at
		for r.at < len(r.text) && r.text[r.at] >= '0' && r.text[r.at] <= '9' {
			r.at += 1
		}
		return r.at > start
	}
	start := r.at
	take(r, '-')
	if !take(r, '0') {
		digits(r) or_return
	}
	if take(r, '.') {
		digits(r) or_return
	}
	if take(r, 'e') || take(r, 'E') {
		if !take(r, '+') {
			take(r, '-')
		}
		digits(r) or_return
	}
	return {kind = .Number, text = r.text[start:r.at]}, true
}

@(private = "file")
read_string :: proc(r: ^Json_Reader) -> (text: string, ok: bool) {
	take(r, '"') or_return
	start := r.at
	escaped := false
	scan: for {
		if r.at >= len(r.text) {
			return
		}
		switch r.text[r.at] {
		case '"':
			break scan
		case '\\':
			escaped = true
			r.at += 2
		case 0 ..< ' ':
			return
		case:
			r.at += 1
		}
	}
	raw := r.text[start:r.at]
	r.at += 1
	if !escaped {
		return raw, true
	}
	return unescape(raw)
}

@(private = "file")
unescape :: proc(raw: string) -> (text: string, ok: bool) {
	// An escape is never shorter than what it stands for.
	out := make([]u8, len(raw))
	size := 0
	rest := raw
	for {
		plain := strings.index_byte(rest, '\\')
		if plain < 0 {
			size += copy(out[size:], rest)
			return string(out[:size]), true
		}
		size += copy(out[size:], rest[:plain])
		c := rest[plain + 1]
		rest = rest[plain + 2:]
		switch c {
		case '"', '\\', '/':
			out[size] = c
		case 'n':
			out[size] = '\n'
		case 'r':
			out[size] = '\r'
		case 't':
			out[size] = '\t'
		case 'b':
			out[size] = '\b'
		case 'f':
			out[size] = '\f'
		case 'u':
			char := rune(hex4(rest) or_return)
			rest = rest[4:]
			if utf16.is_surrogate(char) {
				// Half a pair stands for nothing and becomes U+FFFD.
				first := char
				char = utf8.RUNE_ERROR
				if strings.has_prefix(rest, "\\u") {
					second := rune(hex4(rest[2:]) or_return)
					if pair := utf16.decode_surrogate_pair(first, second); pair != utf8.RUNE_ERROR {
						char = pair
						rest = rest[6:]
					}
				}
			}
			bytes, width := utf8.encode_rune(char)
			size += copy(out[size:], bytes[:width])
			continue
		case:
			return
		}
		size += 1
	}
}

@(private = "file")
hex4 :: proc(text: string) -> (value: u32, ok: bool) {
	if len(text) < 4 {
		return
	}
	for c in transmute([]u8)text[:4] {
		value <<= 4
		switch c {
		case '0' ..= '9':
			value += u32(c - '0')
		case 'a' ..= 'f':
			value += u32(c - 'a') + 10
		case 'A' ..= 'F':
			value += u32(c - 'A') + 10
		case:
			return 0, false
		}
	}
	return value, true
}
