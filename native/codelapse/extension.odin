package codelapse

import "core:os"
import "core:strings"
import "core:time"

// Talks to the extension in a running VS Code, which answers what needs the
// editor or its search index. It listens on a socket, or a named pipe on
// Windows, and leaves the address and a key in the workspace. Each message is
// one line of JSON.

Extension :: struct {
	channel:  Channel,
	received: [dynamic]u8,
	// How much of received has been handed out.
	used:     int,
	last_id:  int,
}

@(private = "file")
find_connection_file :: proc(folder: string) -> (value: Json_Value, found: bool) {
	LEVELS :: 5
	dir := folder
	for _ in 0 ..< LEVELS {
		data, _, err := fs_read(join_path(dir, ".vscode/codelapse-connection.json"))
		if err == .None {
			if parsed, json_err := json_parse(string(data)); json_err == nil && parsed.kind == .Object {
				return parsed, true
			}
		}
		parent := parent_path(dir)
		if parent == "" || parent == dir {
			break
		}
		dir = parent
	}
	return
}

connect_extension :: proc(folder: string) -> (extension: ^Extension, err: Error) {
	file, found := find_connection_file(folder)
	if !found {
		return nil, "it has left no connection file"
	}
	address := json_get_text(file, "socketPath")
	token, has_token := json_get(file, "authToken")
	if address == "" || !has_token {
		return nil, "its connection file is incomplete; restart VS Code"
	}
	extension = new(Extension)
	if !open_channel(&extension.channel, address, options.timeout_ms) {
		return nil, "it does not listen any more"
	}
	data := Json_Value {
		kind = .Object,
	}
	set_path(&data, "token", token)
	result, _, ask_err := send_request(extension, "authenticate", data)
	if ask_err == nil {
		if confirmed, _ := json_get(result, "authenticated"); confirmed.kind != .True {
			ask_err = "it did not accept the key"
		}
	}
	if ask_err != nil {
		close_channel(&extension.channel)
		return nil, ask_err
	}
	return extension, nil
}

// The next line the extension sent. Not ok when it is gone or, with a limit,
// silent for that long.
receive_line :: proc(extension: ^Extension, timeout_ms: int) -> (line: string, err: Error) {
	MOST :: 256 << 20
	seen := extension.used
	started := time.tick_now()
	for {
		if end := strings.index_byte(string(extension.received[seen:]), '\n'); end >= 0 {
			line = strings.clone(string(extension.received[extension.used:seen + end]))
			extension.used = seen + end + 1
			if extension.used == len(extension.received) {
				clear(&extension.received)
				extension.used = 0
			}
			return line, nil
		}
		seen = len(extension.received)
		if seen > MOST {
			return "", "it sent an answer that is too large"
		}
		left := -1
		if timeout_ms >= 0 {
			left = timeout_ms - int(time.tick_since(started) / time.Millisecond)
			if left <= 0 {
				return "", "it did not answer in time"
			}
		}
		buffer: [64 * 1024]u8
		n, waited := read_channel(&extension.channel, buffer[:], left)
		if waited {
			continue
		}
		if n <= 0 {
			return "", "it closed the connection"
		}
		append(&extension.received, ..buffer[:n])
	}
}

// refused says that the error is the extension's own answer.
send_request :: proc(extension: ^Extension, method: string, data: Json_Value) -> (result: Json_Value, refused: bool, err: Error) {
	extension.last_id += 1
	j: Json
	json_begin(&j, '{')
	json_field(&j, "id", i64(extension.last_id))
	json_field(&j, "method", method)
	json_value(&j, "data", data)
	json_end(&j, '}')
	strings.write_byte(&j.out, '\n')
	if !write_channel(&extension.channel, j.out.buf[:]) {
		return {}, false, "it closed the connection"
	}
	for {
		line := receive_line(extension, options.timeout_ms) or_return
		message, json_err := json_parse(line)
		if json_err != nil {
			return {}, false, "it sent something that is not JSON"
		}
		id, has_id := json_get(message, "id")
		if json_get_text(message, "type") == "event" || (has_id && int(number_of(id)) != extension.last_id) {
			continue
		}
		if success, _ := json_get(message, "success"); success.kind != .True {
			reason := json_get_text(message, "error")
			return {}, true, reason if reason != "" else "Unknown error"
		}
		result, _ = json_get(message, "result")
		return result, false, nil
	}
}

// Asks one thing. connected tells an extension that refused from one that is
// not there.
ask_extension :: proc(call: ^Call, method: string, data: Json_Value) -> (result: Json_Value, connected: bool, err: Error) {
	extension, connect_err := connect_extension(call.folder)
	if connect_err == nil {
		defer close_channel(&extension.channel)
		result, connected, connect_err = send_request(extension, method, data)
		if connect_err == nil || connected {
			return result, true, connect_err
		}
	}
	return {}, false, errorf("This needs VS Code, running with the CodeLapse extension in this folder. The extension cannot be reached: %s.", connect_err.(string))
}

// Prints log lines until the extension stops or somebody presses Ctrl+C.
follow_logs :: proc(call: ^Call, data: Json_Value) -> Error {
	extension, connect_err := connect_extension(call.folder)
	if connect_err != nil {
		return errorf("Following the log needs VS Code, running with the CodeLapse extension in this folder. The extension cannot be reached: %s.", connect_err.(string))
	}
	defer close_channel(&extension.channel)
	if _, _, err := send_request(extension, "streamLogs", data); err != nil {
		return err
	}
	call.printed = true
	for {
		line, err := receive_line(extension, -1)
		if err != nil {
			return nil
		}
		message, json_err := json_parse(line)
		event, _ := json_get(message, "event")
		if json_err == nil && json_get_text(event, "type") == "log" {
			entry, _ := json_get(event, "data")
			j: Json
			json_value(&j, "", entry)
			if !print_out(strings.to_string(j.out)) {
				return nil
			}
		}
		free_all(context.temp_allocator)
	}
}

// A path the user typed, seen from where the command was run.
typed_path :: proc(call: ^Call, typed: string) -> string {
	path := typed
	when ODIN_OS == .Windows {
		path, _ = strings.replace_all(typed, "\\", "/")
	}
	return path if os.is_absolute_path(path) else join_path(call.folder, path)
}

read_json_file :: proc(call: ^Call, typed: string) -> (value: Json_Value, err: Error) {
	data, _, read_err := fs_read(typed_path(call, typed))
	if read_err != .None {
		return {}, errorf("Cannot read %s: %s", typed, fs_error_text(read_err))
	}
	json_err: Error
	value, json_err = json_parse(string(data))
	if json_err != nil {
		return {}, errorf("%s is %s", typed, json_err.(string))
	}
	return value, nil
}
