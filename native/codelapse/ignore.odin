package codelapse

import "core:strings"

// The rules of .gitignore files, as git applies them: the last matching rule
// wins, rules in deeper folders win over rules further up, and nothing inside
// an ignored folder can be brought back.

Rule :: struct {
	pattern:  string,
	negated:  bool,
	dir_only: bool,
	// Matches the path from the rule's own folder, not just a name.
	anchored: bool,
	shape:    Shape,
	// How much of an anchored Wild pattern comes before its first wildcard.
	// Git compares that part on its own, so in "a**/b" the stars count as the
	// start of a pattern and the rule also matches "ab".
	literal:  int,
}

// Most patterns are plain names or have one star at an end. Those are compared
// directly, which matters when every file is checked against every rule.
Shape :: enum {
	Wild,
	Exact,
	Starts,
	Ends,
	Contains,
}

// The rules of one folder. up leads to the folder above and, last, to the
// built-in rules.
Rules :: struct {
	up:    ^Rules,
	base:  string,
	rules: []Rule,
}

// Lowest priority, so a project can bring any of these back with "!".
BUILT_IN_RULES :: `node_modules
venv
.venv
.snapshotignore
.vscode/codelapse.json
**/.vscode/codelapse.json
*.backup-*
*.codelapse-tmp*
`

parse_rules :: proc(up: ^Rules, base, text: string) -> ^Rules {
	rules := make([dynamic]Rule)
	rest := strings.trim_prefix(text, "\ufeff")
	for full_line in strings.split_iterator(&rest, "\n") {
		line := strings.trim_suffix(full_line, "\r")
		if strings.has_prefix(line, "#") {
			continue
		}
		// Spaces at the end count only when written as "\ ".
		for strings.has_suffix(line, " ") {
			slashes := 0
			for i := len(line) - 2; i >= 0 && line[i] == '\\'; i -= 1 {
				slashes += 1
			}
			if slashes % 2 == 1 {
				break
			}
			line = line[:len(line) - 1]
		}
		rule: Rule
		if strings.has_prefix(line, "!") {
			rule.negated = true
			line = line[1:]
		}
		if strings.has_suffix(line, "/") {
			rule.dir_only = true
			line = line[:len(line) - 1]
		}
		if line == "" {
			continue
		}
		rule.anchored = strings.contains(line, "/")
		if strings.has_prefix(line, "/") {
			line = line[1:]
		}
		rule.shape, rule.pattern = simplify(strings.clone(line), rule.anchored)
		if rule.shape == .Wild && rule.anchored {
			rule.literal = strings.index_any(rule.pattern, WILDCARDS)
		}
		append(&rules, rule)
	}
	return new_clone(Rules{up, strings.clone(base), rules[:]})
}

WILDCARDS :: "*?[\\"

simplify :: proc(pattern: string, anchored: bool) -> (Shape, string) {
	if !strings.contains_any(pattern, WILDCARDS) {
		return .Exact, pattern
	}
	inner := strings.trim_prefix(pattern, "*")
	core := strings.trim_suffix(inner, "*")
	if anchored || strings.contains_any(core, WILDCARDS) {
		return .Wild, pattern
	}
	switch {
	case len(inner) < len(pattern) && len(core) < len(inner):
		return .Contains, core
	case len(inner) < len(pattern):
		return .Ends, core
	}
	return .Starts, core
}

is_ignored :: proc(rules: ^Rules, folder, name: string, is_dir, fold_case: bool) -> bool {
	for set := rules; set != nil; set = set.up {
		#reverse for rule in set.rules {
			if rule.dir_only && !is_dir {
				continue
			}
			subject := name
			if rule.anchored {
				path := join_path(folder, name, context.temp_allocator)
				subject = path if set.base == "" else path[len(set.base) + 1:]
			}
			pattern := rule.pattern
			if fold_case && rule.shape != .Wild {
				subject = strings.to_lower(subject, context.temp_allocator)
				pattern = strings.to_lower(pattern, context.temp_allocator)
			}
			matches: bool
			switch rule.shape {
			case .Exact:
				matches = pattern == subject
			case .Starts:
				matches = strings.has_prefix(subject, pattern)
			case .Ends:
				matches = strings.has_suffix(subject, pattern)
			case .Contains:
				matches = strings.contains(subject, pattern)
			case .Wild:
				at := rule.literal
				if len(subject) >= at && same_text(pattern[:at], subject[:at], fold_case) {
					matches = wild_match(pattern[at:], subject[at:], fold_case) == .Match
				}
			}
			if matches {
				return !rule.negated
			}
		}
	}
	return false
}

Match_Result :: enum {
	Match,
	No_Match,
	// No longer text can match either, so callers stop trying. This keeps
	// patterns with many stars from taking exponential time.
	Give_Up,
	Give_Up_To_Double_Star,
}

fold :: proc(c: u8, fold_case: bool) -> u8 {
	return c + 32 if fold_case && c >= 'A' && c <= 'Z' else c
}

same_text :: proc(a, b: string, fold_case: bool) -> bool {
	for i in 0 ..< len(a) {
		if fold(a[i], fold_case) != fold(b[i], fold_case) {
			return false
		}
	}
	return true
}

// Works byte by byte, like git.
wild_match :: proc(pattern, text: string, fold_case: bool) -> Match_Result {
	p, t := 0, 0
	for ; p < len(pattern); p += 1 {
		pc := pattern[p]
		if t >= len(text) && pc != '*' {
			return .Give_Up
		}
		switch pc {
		case '?':
			if text[t] == '/' {
				return .No_Match
			}
		case '*':
			start := p
			for p + 1 < len(pattern) && pattern[p + 1] == '*' {
				p += 1
			}
			crosses_folders := false
			if p > start {
				before := start == 0 || pattern[start - 1] == '/'
				after := p + 1 == len(pattern) || pattern[p + 1] == '/'
				if before && after {
					crosses_folders = true
					// "**/" also matches no folder at all.
					if p + 1 < len(pattern) && wild_match(pattern[p + 2:], text[t:], fold_case) == .Match {
						return .Match
					}
				}
			}
			rest := pattern[p + 1:]
			if rest == "" {
				if !crosses_folders && strings.contains(text[t:], "/") {
					return .Give_Up_To_Double_Star
				}
				return .Match
			}
			for {
				result := wild_match(rest, text[t:], fold_case)
				if result == .Match || result == .Give_Up {
					return result
				}
				if result == .Give_Up_To_Double_Star && !crosses_folders {
					return result
				}
				if t >= len(text) {
					return .Give_Up
				}
				if !crosses_folders && text[t] == '/' {
					return .Give_Up_To_Double_Star
				}
				t += 1
			}
		case '[':
			next, matches, valid := match_set(pattern, p, text[t], fold_case)
			if !valid {
				return .Give_Up
			}
			if !matches || text[t] == '/' {
				return .No_Match
			}
			p = next
		case '\\':
			p += 1
			if p >= len(pattern) || fold(pattern[p], fold_case) != fold(text[t], fold_case) {
				return .No_Match
			}
		case:
			if fold(pc, fold_case) != fold(text[t], fold_case) {
				return .No_Match
			}
		}
		t += 1
	}
	return .Match if t == len(text) else .No_Match
}

// Matches one "[...]" set starting at start and returns where it ends.
match_set :: proc(pattern: string, start: int, char: u8, fold_case: bool) -> (end: int, matches, valid: bool) {
	i := start + 1
	negated := i < len(pattern) && (pattern[i] == '!' || pattern[i] == '^')
	if negated {
		i += 1
	}
	c := fold(char, fold_case)
	first := true
	for {
		if i >= len(pattern) {
			return 0, false, false
		}
		low := pattern[i]
		if low == ']' && !first {
			return i, matches != negated, true
		}
		first = false
		if low == '[' && i + 1 < len(pattern) && pattern[i + 1] == ':' {
			close := strings.index(pattern[i + 2:], ":]")
			if close >= 0 {
				in_class, known := match_class(pattern[i + 2:][:close], c, fold_case)
				if !known {
					return 0, false, false
				}
				matches ||= in_class
				i += close + 4
				continue
			}
		}
		if low == '\\' {
			i += 1
			if i >= len(pattern) {
				return 0, false, false
			}
			low = pattern[i]
		}
		high := low
		if i + 2 < len(pattern) && pattern[i + 1] == '-' && pattern[i + 2] != ']' {
			i += 2
			high = pattern[i]
			if high == '\\' {
				i += 1
				if i >= len(pattern) {
					return 0, false, false
				}
				high = pattern[i]
			}
		}
		if c >= low && c <= high {
			matches = true
		} else if fold_case && c >= 'a' && c <= 'z' && c - 32 >= low && c - 32 <= high {
			matches = true
		}
		i += 1
	}
}

match_class :: proc(name: string, c: u8, fold_case: bool) -> (matches, known: bool) {
	lower := c >= 'a' && c <= 'z'
	upper := c >= 'A' && c <= 'Z'
	digit := c >= '0' && c <= '9'
	switch name {
	case "alnum":
		return lower || upper || digit, true
	case "alpha":
		return lower || upper, true
	case "blank":
		return c == ' ' || c == '\t', true
	case "cntrl":
		return c < 32 || c == 127, true
	case "digit":
		return digit, true
	case "graph":
		return c > 32 && c < 127, true
	case "lower":
		return lower, true
	case "print":
		return c >= 32 && c < 127, true
	case "punct":
		return c > 32 && c < 127 && !lower && !upper && !digit, true
	case "space":
		return c == ' ' || (c >= 9 && c <= 13), true
	case "upper":
		return upper || (fold_case && lower), true
	case "xdigit":
		return digit || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F'), true
	}
	return false, false
}
