package codelapse

import "core:encoding/base64"
import "core:fmt"
import "core:slice"
import "core:strings"
import "core:unicode/utf8"

// Writes the JSON the CLI prints. Written by hand because the key order and
// the optional keys are part of what scripts already rely on.

Json :: struct {
	out:         strings.Builder,
	needs_comma: bool,
	depth:       int,
	// Where the values of the outermost object are, so that one of them can
	// be taken out again.
	fields:      [dynamic]Json_Place,
}

Json_Place :: struct {
	name:  string,
	start: int,
	end:   int,
}

// One value of the outermost object, as it was written.
json_picked :: proc(j: ^Json, name: string) -> (text: string, found: bool) {
	for field in j.fields {
		if field.name == name {
			return strings.to_string(j.out)[field.start:field.end], true
		}
	}
	return
}

json_begin :: proc(j: ^Json, bracket: u8, name := "") {
	json_name(j, name)
	strings.write_byte(&j.out, bracket)
	j.needs_comma = false
	j.depth += 1
}

json_end :: proc(j: ^Json, bracket: u8) {
	json_close_field(j)
	j.depth -= 1
	strings.write_byte(&j.out, bracket)
	j.needs_comma = true
}

@(private = "file")
json_close_field :: proc(j: ^Json) {
	if j.depth == 1 && len(j.fields) > 0 && j.fields[len(j.fields) - 1].end == 0 {
		j.fields[len(j.fields) - 1].end = len(j.out.buf)
	}
}

json_name :: proc(j: ^Json, name: string, always := false) {
	json_close_field(j)
	if j.needs_comma {
		strings.write_byte(&j.out, ',')
	}
	if name != "" || always {
		json_text(j, name)
		strings.write_byte(&j.out, ':')
	}
	if j.depth == 1 {
		append(&j.fields, Json_Place{name = name, start = len(j.out.buf)})
	}
	j.needs_comma = true
}

json_text :: proc(j: ^Json, text: string) {
	out := &j.out
	strings.write_byte(out, '"')
	text := text
	for len(text) > 0 {
		r, width := utf8.decode_rune(text)
		switch r {
		case '"':
			strings.write_string(out, `\"`)
		case '\\':
			strings.write_string(out, `\\`)
		case '\n':
			strings.write_string(out, `\n`)
		case '\r':
			strings.write_string(out, `\r`)
		case '\t':
			strings.write_string(out, `\t`)
		case:
			if r < 32 {
				fmt.sbprintf(out, `\u%04x`, int(r))
			} else {
				// Bytes that are not UTF-8 come back as U+FFFD.
				strings.write_rune(out, r)
			}
		}
		text = text[width:]
	}
	strings.write_byte(out, '"')
}

json_field :: proc {
	json_field_text,
	json_field_bool,
	json_field_int,
	json_field_list,
}

json_field_text :: proc(j: ^Json, name, value: string) {
	json_name(j, name)
	json_text(j, value)
}

json_field_bool :: proc(j: ^Json, name: string, value: bool) {
	json_name(j, name)
	strings.write_string(&j.out, "true" if value else "false")
}

json_field_int :: proc(j: ^Json, name: string, value: i64) {
	json_name(j, name)
	strings.write_i64(&j.out, value)
}

json_field_list :: proc(j: ^Json, name: string, values: []string) {
	json_begin(j, '[', name)
	for value in values {
		json_name(j, "")
		json_text(j, value)
	}
	json_end(j, ']')
}

// A value that is JSON already.
json_raw :: proc(j: ^Json, name, text: string) {
	json_name(j, name)
	strings.write_string(&j.out, text)
}

json_null :: proc(j: ^Json, name: string) {
	json_raw(j, name, "null")
}

json_value :: proc(j: ^Json, name: string, value: Json_Value) {
	json_name(j, name)
	json_plain(j, value)
	j.needs_comma = true
}

json_plain :: proc(j: ^Json, value: Json_Value) {
	switch value.kind {
	case .Null:
		strings.write_string(&j.out, "null")
	case .False:
		strings.write_string(&j.out, "false")
	case .True:
		strings.write_string(&j.out, "true")
	case .Number:
		strings.write_string(&j.out, value.text)
	case .Text:
		json_text(j, value.text)
	case .List, .Object:
		is_object := value.kind == .Object
		strings.write_byte(&j.out, '{' if is_object else '[')
		for item, i in value.items {
			if i > 0 {
				strings.write_byte(&j.out, ',')
			}
			if is_object {
				json_text(j, value.names[i])
				strings.write_byte(&j.out, ':')
			}
			json_plain(j, item)
		}
		strings.write_byte(&j.out, '}' if is_object else ']')
	}
}

// The layout of JSON.stringify(value, null, 2).
json_pretty :: proc(out: ^strings.Builder, value: Json_Value, depth := 0) {
	new_line :: proc(out: ^strings.Builder, depth: int) {
		strings.write_byte(out, '\n')
		for _ in 0 ..< depth {
			strings.write_string(out, "  ")
		}
	}
	j: Json
	if len(value.items) == 0 {
		json_plain(&j, value)
		strings.write_string(out, strings.to_string(j.out))
		return
	}
	is_object := value.kind == .Object
	strings.write_byte(out, '{' if is_object else '[')
	for item, i in value.items {
		if i > 0 {
			strings.write_byte(out, ',')
		}
		new_line(out, depth + 1)
		if is_object {
			strings.builder_reset(&j.out)
			json_text(&j, value.names[i])
			strings.write_string(out, strings.to_string(j.out))
			strings.write_string(out, ": ")
		}
		json_pretty(out, item, depth + 1)
	}
	new_line(out, depth)
	strings.write_byte(out, '}' if is_object else ']')
}

json_skipped :: proc(j: ^Json, skipped: []Skipped) {
	if len(skipped) == 0 {
		return
	}
	json_begin(j, '[', "skipped")
	for item in skipped {
		json_begin(j, '{')
		json_field(j, "path", item.path)
		json_field(j, "reason", item.reason)
		if item.kept {
			json_field(j, "keptLastVersion", true)
		}
		json_end(j, '}')
	}
	json_end(j, ']')
}

json_snapshot_fields :: proc(j: ^Json, s: Snapshot) {
	json_field(j, "id", s.id)
	json_field(j, "description", s.description)
	json_field(j, "timestamp", s.timestamp)
	if s.git_branch != "" {
		json_field(j, "gitBranch", s.git_branch)
	}
	if s.git_commit != "" {
		json_field(j, "gitCommitHash", s.git_commit)
	}
	json_field(j, "tags", s.tags)
	if s.notes != "" {
		json_field(j, "notes", s.notes)
	}
	if s.task_reference != "" {
		json_field(j, "taskReference", s.task_reference)
	}
	json_field(j, "isFavorite", s.is_favorite)
	json_field(j, "isSelective", s.is_selective)
	json_field(j, "selectedFiles", s.selected_files)
}

json_snapshot :: proc(j: ^Json, name: string, s: Snapshot) {
	json_begin(j, '{', name)
	json_snapshot_fields(j, s)
	json_end(j, '}')
}

json_content :: proc(j: ^Json, name: string, data: []u8) {
	if utf8.valid_string(string(data)) {
		json_field(j, name, string(data))
	} else {
		json_field(j, name, base64.encode(data))
		json_field(j, "encoding", "base64")
	}
}

json_snapshot_with_files :: proc(j: ^Json, name: string, store: ^Store, s: Snapshot) -> Error {
	files := flatten_tree(store, s.root) or_return
	json_begin(j, '{', name)
	json_snapshot_fields(j, s)
	json_begin(j, '{', "files")
	for path in sorted_paths(files) {
		data := get_object(store, files[path].hash) or_return
		json_begin(j, '{', path)
		json_content(j, "content", data)
		if files[path].kind == .Link {
			json_field(j, "link", true)
		}
		json_end(j, '}')
		delete(data)
	}
	json_end(j, '}')
	json_skipped(j, s.skipped)
	json_end(j, '}')
	return nil
}

sorted_paths :: proc(files: File_Map) -> []string {
	paths := make([dynamic]string, 0, len(files))
	for path in files {
		append(&paths, path)
	}
	slice.sort(paths[:])
	return paths[:]
}
