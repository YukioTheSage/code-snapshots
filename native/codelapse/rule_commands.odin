package codelapse

import "core:fmt"
import "core:slice"
import "core:strconv"
import "core:strings"

// Rules for automatic snapshots. The extension acts on them; they are kept in
// the shared settings file. A rule has no id of its own: its pattern is it.

RULE_COMMANDS := []Command {
	{"rules list", "ls", "", "List the rules", {}, run_rules_list, nil, nil},
	{"rules add", "", "<pattern> <interval>", "Add a rule; the interval is in minutes", {
		{"description", "d", "text", "What the rule is for"},
		{"tags", "t", "tags", "Comma-separated tags"},
		{"disabled", "", "", "Do not use it yet"},
	}, run_rules_add, nil, nil},
	{"rules update", "", "<rule-id>", "Change a rule; its id is its pattern", {
		{"pattern", "p", "pattern", "New pattern"},
		{"interval", "i", "minutes", "New interval"},
		{"description", "d", "text", "New description"},
		{"tags", "t", "tags", "New comma-separated tags"},
		{"enabled", "", "", "Use the rule"},
		{"disabled", "", "", "Stop using the rule"},
	}, run_rules_update, nil, nil},
	{"rules remove", "rm", "<rule-id>", "Remove a rule", {}, run_rules_remove, nil, nil},
	{"rules toggle", "", "<rule-id>", "Turn a rule on or off", {}, run_rules_toggle, nil, nil},
	{"rules test", "", "<pattern>", "Show which files a pattern matches", {
		{"path", "", "path", "Test only this path, which need not exist"},
	}, run_rules_test, nil, nil},
}

RULES_KEY :: "autoSnapshot.rules"

@(private = "file")
Rule_File :: struct {
	settings: Json_Value,
	stat:     Stat,
	rules:    [dynamic]Json_Value,
}

@(private = "file")
read_rule_file :: proc(call: ^Call) -> (file: Rule_File, err: Error) {
	file.settings, file.stat = read_settings_file(call.workspace) or_return
	list, _ := get_path(file.settings, RULES_KEY)
	append(&file.rules, ..list.items)
	return
}

@(private = "file")
write_rule_file :: proc(call: ^Call, file: ^Rule_File) -> Error {
	set_path(&file.settings, RULES_KEY, {kind = .List, items = file.rules[:]})
	if problems := check_settings(file.settings, RULES_KEY); len(problems) > 0 {
		return problems[0]
	}
	return write_settings_file(call.workspace, file.settings, file.stat)
}

@(private = "file")
find_rule :: proc(file: Rule_File, pattern: string) -> (index: int, err: Error) {
	for rule, i in file.rules {
		if json_get_text(rule, "pattern") == pattern {
			return i, nil
		}
	}
	return -1, errorf("No rule matches \"%s\".", pattern)
}

@(private = "file")
enabled_flag :: proc(call: ^Call) -> (enabled, given: bool) {
	enabled = "disabled" not_in call.flags && "no-enabled" not_in call.flags
	return enabled, !enabled || "enabled" in call.flags
}

// Puts what the call gives into the rule.
@(private = "file")
change_rule :: proc(call: ^Call, rule: ^Json_Value) -> Error {
	if pattern, given := call.flags["pattern"]; given {
		set_path(rule, "pattern", {kind = .Text, text = pattern})
	}
	if interval, given := call.flags["interval"]; given {
		minutes, ok := strconv.parse_int(interval, 10)
		if !ok || minutes < 1 {
			return "Invalid interval. Must be a number greater than 0."
		}
		set_path(rule, "intervalMinutes", {kind = .Number, text = fmt.aprint(minutes)})
	}
	if on, given := enabled_flag(call); given {
		set_path(rule, "enabled", {kind = .True if on else .False})
	}
	if description, given := call.flags["description"]; given {
		set_path(rule, "description", {kind = .Text, text = description})
	}
	if "tags" in call.flags || "tags" in call.lists {
		tags := list_flag(call, "tags")
		items := make([]Json_Value, len(tags))
		for tag, i in tags {
			items[i] = {
				kind = .Text,
				text = tag,
			}
		}
		set_path(rule, "tags", {kind = .List, items = items})
	}
	return nil
}

run_rules_list :: proc(call: ^Call) -> Error {
	file := read_rule_file(call) or_return
	json_value(&call.reply, "rules", {kind = .List, items = file.rules[:]})
	json_field(&call.reply, "totalRules", i64(len(file.rules)))
	return nil
}

run_rules_add :: proc(call: ^Call) -> Error {
	file := read_rule_file(call) or_return
	if _, err := find_rule(file, call.args[0]); err == nil {
		return errorf("A rule for \"%s\" already exists.", call.args[0])
	}
	call.flags["pattern"] = call.args[0]
	call.flags["interval"] = call.args[1]
	if _, given := enabled_flag(call); !given {
		call.flags["enabled"] = ""
	}
	rule := Json_Value {
		kind = .Object,
	}
	change_rule(call, &rule) or_return
	append(&file.rules, rule)
	write_rule_file(call, &file) or_return
	json_value(&call.reply, "rule", rule)
	json_field(&call.reply, "message", "Auto-snapshot rule added successfully")
	return nil
}

run_rules_update :: proc(call: ^Call) -> Error {
	file := read_rule_file(call) or_return
	at := find_rule(file, call.args[0]) or_return
	if pattern, given := call.flags["pattern"]; given && pattern != call.args[0] {
		if _, err := find_rule(file, pattern); err == nil {
			return errorf("A rule for \"%s\" already exists.", pattern)
		}
	}
	change_rule(call, &file.rules[at]) or_return
	write_rule_file(call, &file) or_return
	json_value(&call.reply, "rule", file.rules[at])
	json_field(&call.reply, "message", "Auto-snapshot rule updated successfully")
	return nil
}

run_rules_remove :: proc(call: ^Call) -> Error {
	file := read_rule_file(call) or_return
	ordered_remove(&file.rules, find_rule(file, call.args[0]) or_return)
	write_rule_file(call, &file) or_return
	json_field(&call.reply, "ruleId", call.args[0])
	json_field(&call.reply, "message", "Auto-snapshot rule removed successfully")
	return nil
}

run_rules_toggle :: proc(call: ^Call) -> Error {
	file := read_rule_file(call) or_return
	at := find_rule(file, call.args[0]) or_return
	old, _ := json_get(file.rules[at], "enabled")
	enabled := old.kind == .False
	if on, given := enabled_flag(call); given {
		enabled = on
	}
	set_path(&file.rules[at], "enabled", {kind = .True if enabled else .False})
	write_rule_file(call, &file) or_return
	json_field(&call.reply, "ruleId", call.args[0])
	json_field(&call.reply, "enabled", enabled)
	json_value(&call.reply, "rule", file.rules[at])
	json_field(&call.reply, "message", "Auto-snapshot rule enabled" if enabled else "Auto-snapshot rule disabled")
	return nil
}

run_rules_test :: proc(call: ^Call) -> Error {
	patterns := expand_braces(call.args[0]) or_return
	matches: [dynamic]string
	paths := call.lists["paths"]
	if typed, given := call.flags["path"]; given {
		paths = {typed}
	}
	if "path" not_in call.flags && "paths" not_in call.lists {
		// Every file a snapshot would hold now.
		open(call, .Read) or_return
		scan := scan_workspace(call.store, call.config, false) or_return
		all: [dynamic]string
		for folder in scan.folders {
			for item in folder.items {
				if item.child == nil && !item.gone {
					append(&all, join_path(folder.path, item.name))
				}
			}
		}
		slice.sort(all[:])
		paths = all[:]
	}
	for path in paths {
		inside, ok := workspace_path(call.workspace, path)
		if rule_matches(patterns, inside if ok else path) {
			append(&matches, path)
		}
	}
	json_field(&call.reply, "pattern", call.args[0])
	json_field(&call.reply, "matches", matches[:])
	json_field(&call.reply, "matched", matches[:])
	json_field(&call.reply, "totalMatches", i64(len(matches)))
	return nil
}

// ---- Patterns ----

rule_matches :: proc(patterns: []string, path: string) -> bool {
	for pattern in patterns {
		if strings.has_prefix(pattern, "!") {
			if wild_match(pattern[1:], path, false) != .Match {
				return true
			}
		} else if wild_match(pattern, path, false) == .Match {
			return true
		}
	}
	return false
}

// Turns "src/{a,b}/*.{ts,js}" into its four patterns.
expand_braces :: proc(pattern: string) -> (patterns: []string, err: Error) {
	MOST :: 10_000
	todo, done: [dynamic]string
	append(&todo, pattern)
	next: for len(todo) > 0 {
		text := pop(&todo)
		if len(todo) + len(done) > MOST {
			return nil, "This pattern stands for too many others"
		}
		// The first { with a , that belongs to it.
		for brace in 0 ..< len(text) {
			if text[brace] != '{' || (brace > 0 && text[brace - 1] == '\\') {
				continue
			}
			cuts: [dynamic]int
			append(&cuts, brace)
			depth := 0
			for i in brace ..< len(text) {
				switch text[i] {
				case '{':
					depth += 1
				case ',':
					if depth == 1 {
						append(&cuts, i)
					}
				case '}':
					depth -= 1
				}
				if depth == 0 {
					append(&cuts, i)
					break
				}
			}
			if depth != 0 || len(cuts) < 3 {
				continue
			}
			end := cuts[len(cuts) - 1]
			for cut, i in cuts[:len(cuts) - 1] {
				append(&todo, strings.concatenate({text[:brace], text[cut + 1:cuts[i + 1]], text[end + 1:]}))
			}
			continue next
		}
		append(&done, text)
	}
	return done[:], nil
}
