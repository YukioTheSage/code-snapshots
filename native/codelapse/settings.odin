package codelapse

import "core:fmt"
import "core:os"
import "core:strconv"
import "core:strings"

// Settings live in .vscode/codelapse.json, shared with the extension. What
// counts is the default, then the file, then the environment, and last what
// "serve" was started with: VS Code has settings of its own.
//
// A change is made to the file alone: nothing from the environment is ever
// written into it, and keys this program does not know stay as they are.

Setting_Kind :: enum {
	Text,
	Number,
	Flag,
	List,
	Group,
}

Setting :: struct {
	key:     string,
	kind:    Setting_Kind,
	default: string,
	// Smallest number, or for text whether it may be empty.
	least:   f64,
	env:     string,
}

ENV_LOCATION :: "CODELAPSE_SNAPSHOT_LOCATION"
ENV_MAX :: "CODELAPSE_MAX_SNAPSHOTS"

// A group comes before what is in it.
SETTINGS := []Setting {
	{"snapshotLocation", .Text, `".snapshots"`, 1, ENV_LOCATION},
	{"maxSnapshots", .Number, "50", 1, ENV_MAX},
	{"maxSnapshotStoreBytes", .Number, "0", 0, ""},
	{"maxFileBytes", .Number, "104857600", 0, ""},
	{"autoSnapshot", .Group, `{"rules":[]}`, 0, ""},
	{"autoSnapshot.rules", .List, "[]", 0, ""},
	{"git", .Group, `{"addCommitInfo":true}`, 0, ""},
	{"git.addCommitInfo", .Flag, "true", 0, ""},
	{"semanticSearch", .Group, `{"enabled":false,"chunkSize":200,"autoIndex":false,"provider":"","apiKey":""}`, 0, ""},
	{"semanticSearch.enabled", .Flag, "false", 0, ""},
	{"semanticSearch.chunkSize", .Number, "200", 1, ""},
	{"semanticSearch.autoIndex", .Flag, "false", 0, ""},
	{"semanticSearch.provider", .Text, `""`, 0, ""},
	{"semanticSearch.apiKey", .Text, `""`, 0, "GEMINI_API_KEY"},
}

KIND_NAMES := [Setting_Kind]string {
	.Text   = "string",
	.Number = "number",
	.Flag   = "boolean",
	.List   = "array",
	.Group  = "object",
}

find_setting :: proc(key: string) -> (setting: Setting, found: bool) {
	for own in SETTINGS {
		if own.key == key {
			return own, true
		}
	}
	return {}, false
}

known_setting :: proc(key: string) -> (setting: Setting, err: Error) {
	found: bool
	setting, found = find_setting(key)
	if !found {
		return {}, errorf("Invalid configuration key path \"%s\". Use \"codelapse config list\" to view valid keys.", key)
	}
	return
}

default_of :: proc(setting: Setting) -> Json_Value {
	value, _ := json_parse(setting.default)
	return value
}

// ---- Values inside values ----

get_path :: proc(value: Json_Value, key: string) -> (found: Json_Value, ok: bool) {
	found = value
	rest := key
	for part in strings.split_iterator(&rest, ".") {
		found, ok = json_get(found, part)
		if !ok {
			return {}, false
		}
	}
	return found, true
}

set_path :: proc(value: ^Json_Value, key: string, item: Json_Value) {
	dot := strings.index_byte(key, '.')
	name := key[:dot] if dot >= 0 else key
	if value.kind != .Object {
		value^ = {
			kind = .Object,
		}
	}
	at := -1
	for own, i in value.names {
		at = i if own == name else at
	}
	if at < 0 {
		items := make([dynamic]Json_Value, 0, len(value.items) + 1)
		names := make([dynamic]string, 0, len(value.names) + 1)
		append(&items, ..value.items)
		append(&names, ..value.names)
		append(&items, Json_Value{})
		append(&names, name)
		value.items, value.names = items[:], names[:]
		at = len(items) - 1
	}
	if dot < 0 {
		value.items[at] = item
	} else {
		set_path(&value.items[at], key[dot + 1:], item)
	}
}

// Also removes a group that has nothing left in it.
remove_path :: proc(value: ^Json_Value, key: string) {
	dot := strings.index_byte(key, '.')
	name := key[:dot] if dot >= 0 else key
	items := make([dynamic]Json_Value)
	names := make([dynamic]string)
	for own, i in value.names {
		item := value.items[i]
		if own == name {
			if dot < 0 {
				continue
			}
			remove_path(&item, key[dot + 1:])
			if item.kind == .Object && len(item.items) == 0 {
				continue
			}
		}
		append(&items, item)
		append(&names, own)
	}
	value.items, value.names = items[:], names[:]
}

// Removes a setting, or all of them, and leaves unknown keys in place.
remove_settings :: proc(value: ^Json_Value, only := "") {
	for setting in SETTINGS {
		if only != "" && !is_in_setting(setting.key, only) {
			continue
		}
		item, found := get_path(value^, setting.key)
		if found && (setting.kind != .Group || item.kind != .Object) {
			remove_path(value, setting.key)
		}
	}
}

is_in_setting :: proc(key, group: string) -> bool {
	return key == group || (len(key) > len(group) && key[len(group)] == '.' && strings.has_prefix(key, group))
}

// Groups are merged; everything else is replaced.
merge_values :: proc(base: ^Json_Value, over: Json_Value) {
	for name, i in over.names {
		item := over.items[i]
		own, found := json_get(base^, name)
		if found && own.kind == .Object && item.kind == .Object {
			merge_values(&own, item)
			item = own
		}
		set_path(base, name, item)
	}
}

// ---- Reading ----

settings_path :: proc(workspace: string) -> string {
	return join_path(workspace, ".vscode/codelapse.json")
}

read_settings_file :: proc(workspace: string) -> (value: Json_Value, stat: Stat, err: Error) {
	path := settings_path(workspace)
	data, file_stat, read_err := fs_read(path)
	if read_err == .Not_Found || (read_err == .None && strings.trim_space(string(data)) == "") {
		return {kind = .Object}, file_stat, nil
	}
	if read_err != .None {
		return {}, {}, errorf("Cannot read %s: %s", path, fs_error_text(read_err))
	}
	json_err: Error
	value, json_err = json_parse(string(data))
	if json_err != nil {
		return {}, {}, errorf("%s is %s", path, json_err.(string))
	}
	if value.kind != .Object {
		return {}, {}, errorf("%s must hold an object", path)
	}
	return value, file_stat, nil
}

number_of :: proc(value: Json_Value) -> f64 {
	number, _ := strconv.parse_f64(value.text)
	return number
}

// What is wrong with the settings in value. With only, just that
// setting is looked at, or that group.
check_settings :: proc(value: Json_Value, only := "") -> (problems: [dynamic]string) {
	for setting in SETTINGS {
		item, found := get_path(value, setting.key)
		if !found || (only != "" && !is_in_setting(setting.key, only)) {
			continue
		}
		if problem := check_setting(setting, item); problem != "" {
			append(&problems, problem)
		}
	}
	return
}

check_setting :: proc(setting: Setting, value: Json_Value) -> string {
	wrong :: proc(key: string, wanted: Setting_Kind, value: Json_Value) -> string {
		return fmt.aprintf("Configuration key \"%s\" expects %s, received %s", key, KIND_NAMES[wanted], KIND_NAMES[kind_of(value) or_else .Text] if value.kind != .Null else "null")
	}
	if kind, ok := kind_of(value); !ok || kind != setting.kind {
		return wrong(setting.key, setting.kind, value)
	}
	#partial switch setting.kind {
	case .Text:
		if setting.least > 0 && value.text == "" {
			return fmt.aprintf("%s must not be empty", setting.key)
		}
	case .Number:
		number := number_of(value)
		if number < setting.least {
			return fmt.aprintf("%s must be at least %v", setting.key, int(setting.least))
		}
		if number != f64(i64(number)) || number > 1 << 53 {
			return fmt.aprintf("%s must be a whole number", setting.key)
		}
	case .List:
		// The only list is that of the automatic snapshots.
		for rule, i in value.items {
			at := fmt.aprintf("%s[%d]", setting.key, i)
			if rule.kind != .Object {
				return wrong(at, .Group, rule)
			}
			pattern, _ := json_get(rule, "pattern")
			if pattern.kind != .Text || pattern.text == "" {
				return fmt.aprintf("%s.pattern must be a non-empty string", at)
			}
			minutes, _ := json_get(rule, "intervalMinutes")
			if minutes.kind != .Number || number_of(minutes) < 1 {
				return fmt.aprintf("%s.intervalMinutes must be at least 1", at)
			}
			if enabled, found := json_get(rule, "enabled"); found && enabled.kind != .True && enabled.kind != .False {
				return wrong(fmt.aprintf("%s.enabled", at), .Flag, enabled)
			}
		}
	}
	return ""
}

kind_of :: proc(value: Json_Value) -> (kind: Setting_Kind, ok: bool) {
	switch value.kind {
	case .Null:
		return
	case .Text:
		return .Text, true
	case .Number:
		return .Number, true
	case .True, .False:
		return .Flag, true
	case .List:
		return .List, true
	case .Object:
		return .Group, true
	}
	return
}

// The value the environment gives a setting. A useless one is ignored.
from_environment :: proc(setting: Setting) -> (value: Json_Value, found: bool) {
	text := os.get_env(setting.env, context.allocator) if setting.env != "" else ""
	if text == "" {
		return
	}
	value = {
		kind = .Number if setting.kind == .Number else .Text,
		text = text,
	}
	if setting.kind == .Number {
		number, ok := strconv.parse_int(text, 10)
		if !ok || f64(number) < setting.least {
			warn("Ignoring %s=\"%s\": it must be a number of at least %v", setting.env, text, int(setting.least))
			return {}, false
		}
	}
	return value, true
}

// All settings with their defaults filled in.
load_settings :: proc(workspace: string) -> (value: Json_Value, err: Error) {
	file, _ := read_settings_file(workspace) or_return
	if problems := check_settings(file); len(problems) > 0 {
		return {}, errorf("%s: %s", settings_path(workspace), strings.join(problems[:], "; "))
	}
	value.kind = .Object
	for setting in SETTINGS {
		// The search key and provider are absent until they are set.
		if setting.kind != .Group && setting.default != `""` {
			set_path(&value, setting.key, default_of(setting))
		}
	}
	merge_values(&value, file)
	for setting in SETTINGS {
		if item, found := from_environment(setting); found {
			set_path(&value, setting.key, item)
		}
	}
	merge_values(&value, options.settings)
	return value, nil
}

load_config :: proc(workspace: string) -> (config: Config, err: Error) {
	settings := load_settings(workspace) or_return
	number :: proc(settings: Json_Value, key: string) -> i64 {
		value, _ := get_path(settings, key)
		return i64(number_of(value))
	}
	location, _ := get_path(settings, "snapshotLocation")
	commit_info, _ := get_path(settings, "git.addCommitInfo")
	config = {
		max_snapshots   = int(number(settings, "maxSnapshots")),
		max_store_bytes = number(settings, "maxSnapshotStoreBytes"),
		max_file_bytes  = number(settings, "maxFileBytes"),
		add_commit_info = commit_info.kind == .True,
	}
	config.location = check_location(workspace, location.text) or_return
	return config, nil
}

check_location :: proc(workspace, typed: string) -> (location: string, err: Error) {
	path, inside := workspace_path(workspace, typed)
	if !inside || is_git_name(base_name(path)) {
		return "", errorf("The snapshot folder must be inside the workspace, not %q", typed)
	}
	return path, nil
}

// ---- Writing ----

write_settings_file :: proc(workspace: string, value: Json_Value, old: Stat) -> Error {
	path := settings_path(workspace)
	folder := parent_path(path)
	for part in ([?]string{folder, path}) {
		if stat, _ := fs_lstat(part); stat.kind == .Link {
			return errorf("Refusing to write %s: it is a link", part)
		}
	}
	if err := make_dirs(folder); err != .None {
		return errorf("Cannot create %s: %s", folder, fs_error_text(err))
	}
	out := strings.builder_make()
	json_pretty(&out, value)
	strings.write_byte(&out, '\n')
	// It may hold a key, so it keeps its permissions.
	if err := write_file_safely(path, out.buf[:], folder, old.mode); err != .None {
		return errorf("Cannot write %s: %s", path, fs_error_text(err))
	}
	return nil
}

// ---- Commands ----

CONFIG_COMMANDS := []Command {
	{"config get", "", "[key]", "Show the settings, or one of them", {}, run_config_get, nil, nil},
	{"config set", "", "<key> <value>", "Change a setting", {}, run_config_set, nil, nil},
	{"config reset", "", "[key]", "Set everything, or one setting, back to its default", {}, run_config_reset, nil, nil},
	{"config list", "", "", "List all settings and their defaults", {}, run_config_list, nil, nil},
	{"config validate", "", "", "Check the settings", {}, run_config_validate, nil, nil},
	{"config export", "", "<file-path>", "Write the settings to a file, without keys and tokens", {
		{"format", "f", "format", "json or yaml"},
	}, run_config_export, nil, nil},
	{"config import", "", "<file-path>", "Read the settings from a file", {
		{"merge", "", "", "Keep the settings the file does not have"},
	}, run_config_import, nil, nil},
}

run_config_get :: proc(call: ^Call) -> Error {
	settings := load_settings(call.workspace) or_return
	key := call.args[0] if len(call.args) > 0 else ""
	value, found := get_path(settings, key)
	if key == "" {
		value, found = settings, true
	}
	if found {
		json_value(&call.reply, "config", value)
	}
	json_field(&call.reply, "key", key if key != "" else "all")
	return nil
}

parse_typed :: proc(setting: Setting, text: string) -> (value: Json_Value, err: Error) {
	if setting.kind == .Text {
		return {kind = .Text, text = text}, nil
	}
	json_err: Error
	value, json_err = json_parse(text)
	if json_err == nil {
		return value, nil
	}
	if strings.has_prefix(text, "{") || strings.has_prefix(text, "[") {
		return {}, errorf("Invalid JSON value: %s", json_err.(string))
	}
	return {kind = .Text, text = text}, nil
}

run_config_set :: proc(call: ^Call) -> Error {
	key := call.args[0]
	setting := known_setting(key) or_return
	value := parse_typed(setting, call.args[1]) or_return
	file, stat := read_settings_file(call.workspace) or_return
	old_location, _ := get_path(file, "snapshotLocation")
	set_path(&file, key, value)
	// Other settings may be wrong; this is also how they are put right.
	if problems := check_settings(file, key); len(problems) > 0 {
		return problems[0]
	}
	warning := ""
	if key == "snapshotLocation" {
		check_location(call.workspace, value.text) or_return
		if old := old_location.text if old_location.text != "" else ".snapshots"; old != value.text {
			warning = fmt.aprintf("Snapshots that are in %s are not moved.", old)
		}
	}
	for own in SETTINGS {
		if is_in_setting(own.key, key) {
			if _, found := from_environment(own); found {
				warning = fmt.aprintf("%s is set in the environment and is used instead of this value.", own.env)
			}
		}
	}
	write_settings_file(call.workspace, file, stat) or_return
	json_field(&call.reply, "key", key)
	json_value(&call.reply, "value", value)
	if warning != "" {
		json_field(&call.reply, "warning", warning)
	}
	json_field(&call.reply, "message", "Configuration updated successfully")
	return nil
}

run_config_reset :: proc(call: ^Call) -> Error {
	file, stat := read_settings_file(call.workspace) or_return
	if len(call.args) > 0 {
		key := call.args[0]
		setting := known_setting(key) or_return
		remove_settings(&file, key)
		write_settings_file(call.workspace, file, stat) or_return
		json_field(&call.reply, "key", key)
		json_value(&call.reply, "resetValues", default_of(setting))
		json_field(&call.reply, "message", fmt.aprintf("Configuration key \"%s\" reset to default", key))
		return nil
	}
	defaults := Json_Value {
		kind = .Object,
	}
	remove_settings(&file)
	for setting in SETTINGS {
		if setting.kind != .Group && setting.default != `""` {
			set_path(&defaults, setting.key, default_of(setting))
		}
	}
	write_settings_file(call.workspace, file, stat) or_return
	json_field(&call.reply, "key", "all")
	json_value(&call.reply, "resetValues", defaults)
	json_field(&call.reply, "message", "All configuration reset to defaults")
	return nil
}

run_config_list :: proc(call: ^Call) -> Error {
	j := &call.reply
	keys: File_Map
	json_begin(j, '{', "schema")
	for setting in SETTINGS {
		keys[setting.key] = {}
		json_begin(j, '{', setting.key)
		json_field(j, "type", KIND_NAMES[setting.kind])
		json_value(j, "default", default_of(setting))
		json_field(j, "description", fmt.aprintf("Configuration for %s", setting.key))
		json_end(j, '}')
	}
	json_end(j, '}')
	json_field(j, "availableKeys", sorted_paths(keys))
	return nil
}

unknown_settings :: proc(value: Json_Value, group := "") -> (keys: [dynamic]string) {
	for name, i in value.names {
		key := strings.concatenate({group, ".", name}) if group != "" else name
		setting, found := find_setting(key)
		if !found {
			append(&keys, key)
		} else if setting.kind == .Group {
			append(&keys, ..unknown_settings(value.items[i], key)[:])
		}
	}
	return
}

run_config_validate :: proc(call: ^Call) -> Error {
	errors, warnings: [dynamic]string
	file, _, err := read_settings_file(call.workspace)
	if err != nil {
		append(&errors, err.(string))
	} else {
		errors = check_settings(file)
		if location, found := get_path(file, "snapshotLocation"); found && location.kind == .Text && location.text != "" {
			if _, location_err := check_location(call.workspace, location.text); location_err != nil {
				append(&errors, location_err.(string))
			}
		}
		for key in unknown_settings(file) {
			append(&warnings, fmt.aprintf("Unknown configuration key \"%s\"", key))
		}
	}
	for setting in SETTINGS {
		if _, found := from_environment(setting); found {
			append(&warnings, fmt.aprintf("%s is set in the environment and is used for %s", setting.env, setting.key))
		}
	}
	json_field(&call.reply, "isValid", len(errors) == 0)
	json_field(&call.reply, "errors", errors[:])
	json_field(&call.reply, "warnings", warnings[:])
	return nil
}

REDACTED :: "[REDACTED]"

redact :: proc(value: Json_Value) -> Json_Value {
	items := make([dynamic]Json_Value)
	for item, i in value.items {
		name := strings.to_lower(value.names[i]) if value.kind == .Object else ""
		if strings.contains(name, "apikey") || strings.contains(name, "token") || strings.contains(name, "secret") {
			append(&items, Json_Value{kind = .Text, text = REDACTED})
		} else {
			append(&items, redact(item))
		}
	}
	result := value
	result.items = items[:]
	return result
}

file_in_workspace :: proc(call: ^Call, typed: string) -> (full: string, err: Error) {
	path, ok := workspace_path(call.workspace, typed)
	if !ok {
		return "", errorf("%s is not inside the workspace", typed)
	}
	return join_path(call.workspace, path), nil
}

run_config_export :: proc(call: ^Call) -> Error {
	format := call.flags["format"] or_else "json"
	if format != "json" && format != "yaml" {
		return errorf("Unknown format \"%s\". Use json or yaml.", format)
	}
	path := file_in_workspace(call, call.args[0]) or_return
	settings := load_settings(call.workspace) or_return
	remove_path(&settings, "semanticSearch.apiKey")
	out := strings.builder_make()
	// JSON is also YAML.
	json_pretty(&out, redact(settings))
	strings.write_byte(&out, '\n')
	folder := parent_path(path)
	if stat, _ := fs_lstat(path); stat.kind != .None && stat.kind != .File {
		return errorf("%s is not a file that can be replaced", call.args[0])
	}
	err := make_dirs(folder)
	if err == .None {
		err = write_file_safely(path, out.buf[:], folder)
	}
	if err != .None {
		return errorf("Cannot write %s: %s", path, fs_error_text(err))
	}
	json_field(&call.reply, "filePath", shown_path(path))
	json_field(&call.reply, "format", format)
	json_field(&call.reply, "message", "Configuration exported successfully (sensitive values redacted)")
	return nil
}

run_config_import :: proc(call: ^Call) -> Error {
	path := file_in_workspace(call, call.args[0]) or_return
	data, _, read_err := fs_read(path)
	if read_err != .None {
		return errorf("Cannot read %s: %s", call.args[0], fs_error_text(read_err))
	}
	given, json_err := json_parse(string(data))
	if json_err != nil {
		return errorf("%s is %s", call.args[0], json_err.(string))
	}
	if given.kind != .Object {
		return errorf("%s must hold an object", call.args[0])
	}
	if problems := check_settings(given); len(problems) > 0 {
		return strings.join(problems[:], "; ")
	}
	if location, found := get_path(given, "snapshotLocation"); found {
		check_location(call.workspace, location.text) or_return
	}
	merge := "merge" in call.flags
	file, stat := read_settings_file(call.workspace) or_return
	keys := make([dynamic]string)
	if !merge {
		remove_settings(&file)
	}
	for setting in SETTINGS {
		value, found := get_path(given, setting.key)
		if !found || value.text == REDACTED {
			continue
		}
		if setting.kind != .Group {
			set_path(&file, setting.key, value)
		}
		// A merge names every value, a replacement what it replaced.
		if setting.kind != .Group if merge else !strings.contains(setting.key, ".") {
			append(&keys, setting.key)
		}
	}
	write_settings_file(call.workspace, file, stat) or_return
	json_field(&call.reply, "filePath", call.args[0])
	json_field(&call.reply, "merge", merge)
	json_field(&call.reply, "importedKeys", keys[:])
	if unknown := unknown_settings(given); len(unknown) > 0 {
		json_field(&call.reply, "warning", fmt.aprintf("Left out unknown keys: %s", strings.join(unknown[:], ", ")))
	}
	json_field(&call.reply, "message", "Configuration imported successfully")
	return nil
}
