package codelapse

import "core:fmt"
import "core:strconv"
import "core:strings"

// Commands the extension answers. Each is described by a table: which option
// goes where in the question, and which part of the answer is shown.

Ask :: struct {
	method: string,
	// The question so far, and where the first argument goes in it.
	fixed:  string,
	arg:    string,
	fields: [][]Ask_Field,
	reply:  []Ask_Reply,
	// Says for what, when --snapshot has to be there.
	needs_snapshot: string,
}

Ask_Kind :: enum {
	Text,
	Whole,
	Number,
	// Comma-separated.
	List,
	// Sends whether it was given.
	Flag,
	// Named "no-...": sends true unless it was given.
	Unless,
	// The two ends of a range.
	Low,
	High,
}

Ask_Field :: struct {
	name:        string,
	short:       string,
	kind:        Ask_Kind,
	path:        string,
	// Empty when nothing is to be sent without the option.
	default:     string,
	description: string,
}

Reply_Kind :: enum {
	// The first argument.
	Arg,
	// Something that was sent.
	Sent,
	Answer,
	// How many there are in a list of the answer.
	Count,
	// "a|b.c": b.c of each item in the list a.
	Each,
	Strongest,
	Fixed,
}

Ask_Reply :: struct {
	name:    string,
	kind:    Reply_Kind,
	path:    string,
	// Used when the answer does not have it. "*" stands for the whole answer.
	default: string,
}

@(private = "file")
SEARCH_FIELDS := []Ask_Field {
	{"limit", "l", .Whole, "limit", "20", "Limit results"},
	{"threshold", "t", .Number, "scoreThreshold", "0.65", "Lowest score, from 0 to 1"},
	{"snapshots", "", .List, "snapshotIds", "", "Only these comma-separated snapshot ids"},
	{"languages", "", .List, "languages", "", "Only these comma-separated languages"},
	{"mode", "m", .Text, "searchMode", "semantic", "semantic, behavioral, pattern or hybrid"},
	{"no-explanations", "", .Unless, "includeExplanations", "", "Leave out why something was found"},
	{"no-relationships", "", .Unless, "includeRelationships", "", "Leave out related code"},
	{"no-quality", "", .Unless, "includeQualityMetrics", "", "Leave out quality metrics"},
	{"context", "c", .Whole, "contextRadius", "5", "Lines to show around a result"},
	{"ranking", "r", .Text, "rankingStrategy", "relevance", "relevance, quality, recency or usage"},
	{"max-per-file", "", .Whole, "maxResultsPerFile", "", "Most results from one file"},
	{"no-diversify", "", .Unless, "enableDiversification", "", "Do not spread results over files"},
}

@(private = "file")
BEHAVIOR_FIELDS := []Ask_Field {
	{"limit", "l", .Whole, "limit", "20", "Limit results"},
	{"threshold", "t", .Number, "scoreThreshold", "0.6", "Lowest score, from 0 to 1"},
	{"snapshots", "", .List, "snapshotIds", "", "Only these comma-separated snapshot ids"},
	{"languages", "", .List, "languages", "", "Only these comma-separated languages"},
	{"no-relationships", "", .Unless, "includeRelationships", "", "Leave out related code"},
	{"context", "c", .Whole, "contextRadius", "5", "Lines to show around a result"},
}

@(private = "file")
PATTERN_FIELDS := []Ask_Field {
	{"limit", "l", .Whole, "limit", "15", "Limit results"},
	{"threshold", "t", .Number, "scoreThreshold", "0.7", "Lowest score, from 0 to 1"},
	{"snapshots", "", .List, "snapshotIds", "", "Only these comma-separated snapshot ids"},
	{"languages", "", .List, "languages", "", "Only these comma-separated languages"},
	{"context", "c", .Whole, "contextRadius", "8", "Lines to show around a result"},
}

@(private = "file")
CRITERIA_FIELDS := []Ask_Field {
	{"complexity-min", "", .Low, "filterCriteria.complexityRange", "", "Lowest complexity"},
	{"complexity-max", "", .High, "filterCriteria.complexityRange", "", "Highest complexity"},
	{"quality-min", "", .Number, "filterCriteria.qualityThreshold", "", "Lowest quality"},
	{"semantic-types", "", .List, "filterCriteria.semanticTypes", "", "Only these kinds of code, such as function,class"},
	{"patterns", "", .List, "filterCriteria.designPatterns", "", "Only with these design patterns"},
	{"exclude-smells", "", .List, "filterCriteria.excludeCodeSmells", "", "Not with these code smells"},
	{"domains", "", .List, "filterCriteria.businessDomains", "", "Only from these business domains"},
}

@(private = "file")
SNAPSHOT_FIELD := []Ask_Field{{"snapshot", "s", .Text, "snapshotId", "", "Snapshot id"}}

@(private = "file")
TYPE_FIELD := []Ask_Field{{"type", "t", .Text, "analysisType", "full", "full, quick or quality"}}

@(private = "file")
INCLUDE_FIELDS := []Ask_Field {
	{"no-relationships", "", .Unless, "includeRelationships", "", "Leave out related code"},
	{"no-quality", "", .Unless, "includeQuality", "", "Leave out quality metrics"},
	{"no-context", "", .Unless, "includeContext", "", "Leave out the surroundings"},
}

@(private = "file")
CHUNKING_FIELDS := []Ask_Field {
	{"strategy", "", .Text, "strategy", "semantic", "semantic, syntactic, fixed or adaptive"},
	{"max-size", "", .Whole, "options.maxChunkSize", "1000", "Most lines in a chunk"},
	{"min-size", "", .Whole, "options.minChunkSize", "50", "Fewest lines in a chunk"},
	{"overlap", "", .Whole, "options.overlap", "0", "Lines two chunks share"},
	{"no-preserve-structure", "", .Unless, "options.preserveStructure", "", "Cut through functions if needed"},
	{"no-context", "", .Unless, "options.includeContext", "", "Leave out the surroundings"},
}

@(private = "file")
LINKS_FIELDS := []Ask_Field {
	{"no-transitive", "", .Unless, "includeTransitive", "", "Only direct ones"},
	{"depth", "d", .Whole, "maxDepth", "3", "How far to follow them"},
	{"no-strength", "", .Unless, "includeStrength", "", "Do not work out how strong they are"},
}

@(private = "file")
NEEDS_SNAPSHOT := []string{"Use --snapshot <id> to specify snapshot"}
@(private = "file")
BATCH_FAILS := []string{"Check that the file holds a list of objects", "Check the path of the file"}

SEARCH_COMMANDS := []Command {
	{
		name = "search query",
		alias = "q",
		args = "<query>",
		description = "Search by meaning",
		run = run_search,
		ask = &{
			method = "enhancedSearch",
			fixed = `{"filterCriteria":{}}`,
			arg = "query",
			fields = {SEARCH_FIELDS, CRITERIA_FIELDS},
			reply = {
				{"query", .Arg, "", ""},
				{"results", .Answer, "results", "*"},
				{"metadata", .Answer, "metadata", "{}"},
				{"suggestions", .Answer, "suggestions", "[]"},
				{"relatedQueries", .Answer, "relatedQueries", "[]"},
				{"enhanced", .Fixed, "", "true"},
			},
		},
		suggestions = {"Check that search is set up in the extension", "Check the options", "Try simpler words"},
	},
	{
		name = "search behavioral",
		args = "<description>",
		description = "Search by what code does",
		run = run_ask,
		ask = &{
			method = "enhancedSearch",
			fixed = `{"searchMode":"behavioral","includeExplanations":true,"filterCriteria":{}}`,
			arg = "query",
			fields = {BEHAVIOR_FIELDS, CRITERIA_FIELDS},
			reply = {
				{"description", .Arg, "", ""},
				{"searchMode", .Fixed, "", `"behavioral"`},
				{"results", .Answer, "results", "*"},
				{"metadata", .Answer, "metadata", "{}"},
				{"behaviorAnalysis.matchedBehaviors", .Each, "results|explanation.matchedConcepts", ""},
				{"behaviorAnalysis.confidenceScores", .Each, "results|explanation.confidenceFactors", ""},
			},
		},
		suggestions = {"Describe the behavior in another way", "Check which snapshots there are"},
	},
	{
		name = "search pattern",
		alias = "p",
		args = "<pattern-type>",
		description = "Search for a design pattern",
		run = run_ask,
		ask = &{
			method = "enhancedSearch",
			fixed = `{"searchMode":"pattern","includeExplanations":true,"includeRelationships":true,"filterCriteria":{}}`,
			arg = "patternType",
			fields = {PATTERN_FIELDS, CRITERIA_FIELDS},
			reply = {
				{"patternType", .Arg, "", ""},
				{"searchMode", .Fixed, "", `"pattern"`},
				{"results", .Answer, "results", "*"},
				{"metadata", .Answer, "metadata", "{}"},
				{"patternAnalysis.foundPatterns", .Each, "results|enhancedMetadata.designPatterns", ""},
				{"patternAnalysis.implementations", .Count, "results", ""},
				{"patternAnalysis.qualityScores", .Each, "results|qualityMetrics.overallScore", ""},
			},
		},
		suggestions = {"Check the spelling of the pattern", "Try a common one, such as Factory, Observer or Strategy"},
	},
	{"search batch", "b", "<queries-file>", "Run several searches from a JSON file", {
		{"no-parallel", "", "", "One after the other"},
		{"concurrency", "", "number", "How many at once (default 3)"},
	}, run_search_batch, nil, BATCH_FAILS},
	{
		name = "search index",
		description = "Prepare snapshots for search",
		run = run_index,
		ask = &{
			method = "indexSnapshots",
			fields = {
				{
					{"all", "", .Flag, "", "", "Every snapshot (the default)"},
					{"snapshots", "", .List, "snapshotIds", "", "Only these comma-separated snapshot ids"},
					{"force", "", .Flag, "force", "", "Also those that are ready"},
					{"purge", "", .Flag, "purgeFirst", "", "Remove what is there first"},
				},
			},
			reply = {
				{"indexing", .Answer, "", ""},
				{"message", .Fixed, "", `"Snapshots indexed successfully"`},
			},
		},
	},
}

ENHANCED_SEARCH_COMMANDS := []Command {
	{
		name = "search-enhanced query",
		alias = "q",
		args = "<query>",
		description = "Search by meaning",
		run = run_ask,
		ask = &{
			method = "enhancedSearch",
			fixed = `{"filterCriteria":{}}`,
			arg = "query",
			fields = {SEARCH_FIELDS, CRITERIA_FIELDS},
			reply = {
				{"query", .Arg, "", ""},
				{"results", .Answer, "", ""},
				{"metadata", .Answer, "metadata", "{}"},
				{"suggestions", .Answer, "suggestions", "[]"},
				{"relatedQueries", .Answer, "relatedQueries", "[]"},
			},
		},
		suggestions = {"Check that search is set up in the extension", "Check the options"},
	},
	{
		name = "search-enhanced behavioral",
		args = "<description>",
		description = "Search by what code does",
		run = run_ask,
		ask = &{
			method = "enhancedSearch",
			fixed = `{"searchMode":"behavioral","includeExplanations":true}`,
			arg = "query",
			fields = {BEHAVIOR_FIELDS},
			reply = {
				{"description", .Arg, "", ""},
				{"searchMode", .Fixed, "", `"behavioral"`},
				{"results", .Answer, "", ""},
				{"metadata", .Answer, "metadata", "{}"},
				{"behaviorAnalysis.matchedBehaviors", .Each, "results|explanation.matchedConcepts", ""},
				{"behaviorAnalysis.confidenceScores", .Each, "results|explanation.confidenceFactors", ""},
			},
		},
		suggestions = {"Describe the behavior in another way", "Check which snapshots there are"},
	},
	{
		name = "search-enhanced pattern",
		alias = "p",
		args = "<pattern-type>",
		description = "Search for a design pattern",
		run = run_ask,
		ask = &{
			method = "enhancedSearch",
			fixed = `{"searchMode":"pattern","includeExplanations":true,"includeRelationships":true}`,
			arg = "patternType",
			fields = {PATTERN_FIELDS},
			reply = {
				{"patternType", .Arg, "", ""},
				{"searchMode", .Fixed, "", `"pattern"`},
				{"results", .Answer, "", ""},
				{"metadata", .Answer, "metadata", "{}"},
				{"patternAnalysis.foundPatterns", .Each, "results|enhancedMetadata.designPatterns", ""},
				{"patternAnalysis.implementations", .Count, "results", ""},
				{"patternAnalysis.qualityScores", .Each, "results|qualityMetrics.overallScore", ""},
			},
		},
		suggestions = {"Check the spelling of the pattern", "Try a common one, such as Factory, Observer or Strategy"},
	},
	{"search-enhanced batch", "b", "<queries-file>", "Run several searches from a JSON file", {
		{"no-parallel", "", "", "One after the other"},
		{"concurrency", "", "number", "How many at once (default 3)"},
	}, run_search_batch, nil, BATCH_FAILS},
}

ANALYZE_COMMANDS := []Command {
	{
		name = "analyze chunk",
		args = "<chunk-id>",
		description = "Analyse a chunk of code",
		run = run_ask,
		ask = &{
			method = "analyzeChunk",
			arg = "chunkId",
			fields = {SNAPSHOT_FIELD, TYPE_FIELD, INCLUDE_FIELDS},
			reply = {
				{"chunkId", .Arg, "", ""},
				{"analysis", .Answer, "", ""},
				{"summary.qualityScore", .Answer, "analysis.qualityMetrics.overallScore", "0"},
				{"summary.complexityScore", .Answer, "analysis.qualityMetrics.complexityScore", "0"},
				{"summary.relationshipCount", .Count, "analysis.relationships", ""},
				{"summary.securityConcerns", .Count, "analysis.securityConcerns", ""},
			},
		},
		suggestions = {"Check the chunk id", "Check which snapshots there are"},
	},
	{
		name = "analyze file",
		args = "<file-path>",
		description = "Analyse a file in a snapshot",
		run = run_ask,
		ask = &{
			method = "analyzeFile",
			arg = "filePath",
			needs_snapshot = "file analysis",
			fields = {
				SNAPSHOT_FIELD,
				TYPE_FIELD,
				{
					{"no-chunks", "", .Unless, "includeChunks", "", "Leave out its chunks"},
					{"no-metrics", "", .Unless, "includeMetrics", "", "Leave out metrics"},
					{"no-suggestions", "", .Unless, "includeSuggestions", "", "Leave out suggestions"},
				},
			},
			reply = {
				{"filePath", .Arg, "", ""},
				{"snapshotId", .Sent, "snapshotId", ""},
				{"analysis", .Answer, "", ""},
				{"summary.totalChunks", .Answer, "fileMetrics.totalChunks", "0"},
				{"summary.totalLines", .Answer, "fileMetrics.totalLines", "0"},
				{"summary.averageQuality", .Answer, "fileMetrics.averageQuality", "0"},
				{"summary.securityConcerns", .Count, "fileMetrics.securityConcerns", ""},
				{"summary.designPatterns", .Count, "fileMetrics.designPatterns", ""},
			},
		},
		suggestions = {"Check the path of the file", "Check which snapshots there are"},
	},
	{
		name = "analyze quality",
		args = "<target>",
		description = "Measure the quality of code",
		run = run_ask,
		ask = &{
			method = "analyzeQuality",
			fixed = `{"metrics":["all"]}`,
			arg = "target",
			needs_snapshot = "quality analysis",
			fields = {
				SNAPSHOT_FIELD,
				{
					{"metrics", "m", .List, "metrics", "", "Only these comma-separated metrics"},
					{"no-recommendations", "", .Unless, "includeRecommendations", "", "Leave out recommendations"},
					{"no-trends", "", .Unless, "includeTrends", "", "Leave out trends"},
					{"threshold", "", .Number, "threshold", "0.7", "Lowest quality, from 0 to 1"},
				},
			},
			reply = {
				{"target", .Arg, "", ""},
				{"snapshotId", .Sent, "snapshotId", ""},
				{"qualityAnalysis", .Answer, "qualityAnalysis", ""},
				{"summary.overallScore", .Answer, "qualityAnalysis.overallScore", "0"},
				{"summary.improvingMetrics", .Count, "qualityAnalysis.trends.improving", ""},
				{"summary.decliningMetrics", .Count, "qualityAnalysis.trends.declining", ""},
				{"summary.recommendations", .Count, "qualityAnalysis.recommendations", ""},
			},
		},
		suggestions = {"Check the target", "Check which snapshots there are"},
	},
	{
		name = "analyze relationships",
		args = "<chunk-id>",
		description = "Show what a chunk depends on and what depends on it",
		run = run_ask,
		ask = &{
			method = "getChunkDependencies",
			arg = "chunkId",
			fields = {LINKS_FIELDS, {{"types", "", .List, "relationshipTypes", "", "Only these comma-separated kinds"}}},
			reply = {
				{"chunkId", .Arg, "", ""},
				{"relationships", .Answer, "", ""},
				{"summary.directDependencies", .Count, "dependencies.direct", ""},
				{"summary.transitiveDependencies", .Count, "dependencies.transitive", ""},
				{"summary.dependents", .Count, "dependents", ""},
				{"summary.strongestRelationship", .Strongest, "", ""},
			},
		},
		suggestions = {"Check the chunk id", "Check the depth"},
	},
	{"analyze batch", "", "<input-file>", "Run several analyses from a JSON file", {
		{"no-parallel", "", "", "One after the other"},
		{"concurrency", "", "number", "How many at once (default 5)"},
	}, run_analyze_batch, nil, BATCH_FAILS},
}

CHUNK_COMMANDS := []Command {
	{
		name = "chunk file",
		args = "<file-path>",
		description = "Split a file of a snapshot into chunks",
		run = run_ask,
		ask = &{
			method = "enhancedChunkFile",
			arg = "filePath",
			needs_snapshot = "file chunking",
			fields = {SNAPSHOT_FIELD, CHUNKING_FIELDS},
			reply = {
				{"filePath", .Arg, "", ""},
				{"snapshotId", .Sent, "snapshotId", ""},
				{"strategy", .Sent, "strategy", ""},
				{"chunks", .Answer, "chunks", ""},
				{"summary", .Answer, "summary", ""},
				{"metadata", .Answer, "metadata", ""},
			},
		},
		suggestions = {"Check the path of the file", "Check which snapshots there are"},
	},
	{
		name = "chunk snapshot",
		args = "<snapshot-id>",
		description = "Split a whole snapshot into chunks",
		run = run_ask,
		ask = &{
			method = "chunkSnapshot",
			arg = "snapshotId",
			fields = {
				CHUNKING_FIELDS,
				{
					{"patterns", "", .List, "filePatterns", "", "Only files that match these comma-separated patterns"},
					{"no-exclude-binary", "", .Unless, "options.excludeBinary", "", "Also binary files"},
					{"exclude-tests", "", .Flag, "options.excludeTests", "", "Leave out tests"},
				},
			},
			reply = {
				{"snapshotId", .Arg, "", ""},
				{"strategy", .Sent, "strategy", ""},
				{"results", .Answer, "results", ""},
				{"summary", .Answer, "summary", ""},
				{"metadata", .Answer, "metadata", ""},
			},
		},
		suggestions = {"Check which snapshots there are", "Check the patterns"},
	},
	{
		name = "chunk list",
		args = "<snapshot-id>",
		description = "List the chunks of a snapshot",
		run = run_ask,
		ask = &{
			method = "listChunks",
			fixed = `{"filters":{}}`,
			arg = "snapshotId",
			fields = {
				{
					{"file", "f", .Text, "filePath", "", "Only from this file"},
					{"types", "", .List, "filters.semanticTypes", "", "Only these kinds of code"},
					{"quality-min", "", .Number, "filters.qualityThreshold", "", "Lowest quality"},
					{"complexity-min", "", .Low, "filters.complexityRange", "", "Lowest complexity"},
					{"complexity-max", "", .High, "filters.complexityRange", "", "Highest complexity"},
					{"patterns", "", .List, "filters.hasPatterns", "", "Only with these design patterns"},
					{"exclude-smells", "", .List, "filters.excludeSmells", "", "Not with these code smells"},
					{"page", "p", .Whole, "pagination.page", "1", "Page number"},
					{"limit", "l", .Whole, "pagination.limit", "50", "Results on a page"},
					{"sort", "", .Text, "sortBy", "startLine", "startLine, quality, complexity or type"},
					{"order", "", .Text, "sortOrder", "asc", "asc or desc"},
				},
			},
			reply = {
				{"snapshotId", .Arg, "", ""},
				{"chunks", .Answer, "chunks", ""},
				{"pagination", .Answer, "pagination", ""},
				{"filters", .Sent, "filters", ""},
				{"metadata", .Answer, "metadata", ""},
			},
		},
		suggestions = {"Check which snapshots there are", "Check the filters"},
	},
	{
		name = "chunk metadata",
		args = "<chunk-id>",
		description = "Show the details of a chunk",
		run = run_ask,
		ask = &{
			method = "getChunkMetadata",
			arg = "chunkId",
			fields = {INCLUDE_FIELDS, {{"context-radius", "", .Whole, "contextRadius", "5", "Lines to show around it"}}},
			reply = {
				{"chunkId", .Arg, "", ""},
				{"metadata", .Answer, "metadata", ""},
				{"relationships", .Answer, "relationships", ""},
				{"qualityMetrics", .Answer, "qualityMetrics", ""},
				{"responseMetadata", .Answer, "responseMetadata", ""},
			},
		},
		suggestions = {"Check the chunk id"},
	},
	{
		name = "chunk context",
		args = "<chunk-id>",
		description = "Show what is around a chunk",
		run = run_ask,
		ask = &{
			method = "getChunkContext",
			arg = "chunkId",
			fields = {
				{
					{"radius", "r", .Whole, "contextRadius", "5", "Lines to show around it"},
					{"no-file-context", "", .Unless, "includeFileContext", "", "Leave out the file"},
					{"no-architectural", "", .Unless, "includeArchitecturalContext", "", "Leave out the architecture"},
					{"no-business", "", .Unless, "includeBusinessContext", "", "Leave out the business side"},
				},
			},
			reply = {
				{"chunkId", .Arg, "", ""},
				{"context", .Answer, "context", ""},
				{"metadata", .Answer, "metadata", ""},
			},
		},
		suggestions = {"Check the chunk id"},
	},
	{
		name = "chunk dependencies",
		args = "<chunk-id>",
		description = "Show what a chunk depends on",
		run = run_ask,
		ask = &{
			method = "getChunkDependencies",
			arg = "chunkId",
			fields = {LINKS_FIELDS, {{"types", "", .List, "dependencyTypes", "", "Only these comma-separated kinds"}}},
			reply = {
				{"chunkId", .Arg, "", ""},
				{"dependencies", .Answer, "dependencies", ""},
				{"dependents", .Answer, "dependents", ""},
				{"metadata", .Answer, "metadata", ""},
				{"summary.directDependencies", .Count, "dependencies.direct", ""},
				{"summary.transitiveDependencies", .Count, "dependencies.transitive", ""},
				{"summary.totalDependents", .Count, "dependents", ""},
			},
		},
		suggestions = {"Check the chunk id", "Check the depth"},
	},
}

// The options of a command, wherever they are described.
options_of :: proc(command: ^Command) -> []Option {
	if command.ask == nil {
		return command.options
	}
	list: [dynamic]Option
	for fields in command.ask.fields {
		for field in fields {
			value := ""
			switch field.kind {
			case .Text, .List:
				value = "text"
			case .Whole, .Number, .Low, .High:
				value = "number"
			case .Flag, .Unless:
			}
			description := field.description
			if field.default != "" {
				description = fmt.aprintf("%s (default %s)", description, field.default)
			}
			append(&list, Option{field.name, field.short, value, description})
		}
	}
	return list[:]
}

@(private = "file")
text_value :: proc(text: string) -> Json_Value {
	return {kind = .Text, text = text}
}

// Turns the command line into the question for the extension.
build_question :: proc(call: ^Call) -> (data: Json_Value, err: Error) {
	ask := call.command.ask
	data.kind = .Object
	if ask.arg != "" {
		set_path(&data, ask.arg, text_value(call.args[0]))
	}
	if ask.arg == "patternType" {
		set_path(&data, "query", text_value(fmt.aprintf("Find %s pattern implementations", call.args[0])))
	}
	if ask.fixed != "" {
		merge_values(&data, json_parse(ask.fixed) or_return)
	}
	for fields in ask.fields {
		for field in fields {
			text, given := call.flags[field.name]
			value: Json_Value
			#partial switch field.kind {
			case .Flag:
				if field.path != "" {
					set_path(&data, field.path, {kind = .True if given else .False})
				}
				continue
			case .Unless:
				set_path(&data, field.path, {kind = .False if given else .True})
				continue
			}
			if !given {
				text = field.default
			}
			if text == "" {
				continue
			}
			#partial switch field.kind {
			case .Text:
				value = text_value(text)
			case .List:
				items: [dynamic]Json_Value
				for item in split_list(text) {
					append(&items, text_value(item))
				}
				if len(items) == 0 {
					return {}, errorf("Pass at least one value with --%s.", field.name)
				}
				value = {
					kind  = .List,
					items = items[:],
				}
			case .Whole, .Number, .Low, .High:
				number, json_err := json_parse(text)
				_, is_whole := strconv.parse_int(text, 10)
				if json_err != nil || number.kind != .Number || (field.kind == .Whole && !is_whole) {
					return {}, errorf("Invalid %s \"%s\". Use a number.", field.name, text)
				}
				value = number
			}
			if field.kind == .Low || field.kind == .High {
				range, found := get_path(data, field.path)
				if !found {
					range = json_parse("[0,100]") or_return
				}
				range.items[1 if field.kind == .High else 0] = value
				value = range
			}
			set_path(&data, field.path, value)
		}
	}
	return data, nil
}

// An answer can say that the work itself failed.
@(private = "file")
answer_error :: proc(answer: Json_Value) -> Error {
	if success, found := json_get(answer, "success"); !found || success.kind != .False {
		return nil
	}
	reason, _ := json_get(answer, "error")
	text := reason.text if reason.kind == .Text else json_get_text(reason, "message")
	return text if text != "" else "The extension could not do this"
}

@(private = "file")
show_answer :: proc(call: ^Call, data, answer: Json_Value) -> Error {
	shown := Json_Value {
		kind = .Object,
	}
	for field in call.command.ask.reply {
		value: Json_Value
		found := true
		switch field.kind {
		case .Arg:
			value = text_value(call.args[0])
		case .Sent:
			value, found = get_path(data, field.path)
		case .Fixed:
			value = json_parse(field.default) or_return
		case .Answer:
			value, found = answer, true
			if field.path != "" {
				value, found = get_path(answer, field.path)
				found &&= value.kind != .Null
			}
			if !found && field.default != "" {
				value = answer if field.default == "*" else json_parse(field.default) or_return
				found = true
			}
		case .Count:
			list, _ := get_path(answer, field.path)
			value = {
				kind = .Number,
				text = fmt.aprint(len(list.items) if list.kind == .List else 0),
			}
		case .Each:
			bar := strings.index_byte(field.path, '|')
			list, _ := get_path(answer, field.path[:bar])
			items := make([]Json_Value, len(list.items))
			for item, i in list.items {
				items[i], _ = get_path(item, field.path[bar + 1:])
			}
			value = {
				kind  = .List,
				items = items,
			}
		case .Strongest:
			best := f64(-1)
			for path in ([?]string{"dependencies.direct", "dependents"}) {
				list, _ := get_path(answer, path)
				for item in list.items {
					strength, _ := json_get(item, "strength")
					if number_of(strength) > best {
						best, value = number_of(strength), item
					}
				}
			}
		}
		if found {
			set_path(&shown, field.name, value)
		}
	}
	for name, i in shown.names {
		json_value(&call.reply, name, shown.items[i])
	}
	return nil
}

run_ask :: proc(call: ^Call) -> Error {
	ask := call.command.ask
	if ask.needs_snapshot != "" && call.flags["snapshot"] == "" {
		call.suggestions = NEEDS_SNAPSHOT
		return errorf("Snapshot ID is required for %s", ask.needs_snapshot)
	}
	data := build_question(call) or_return
	answer, _ := ask_extension(call, ask.method, data) or_return
	answer_error(answer) or_return
	return show_answer(call, data, answer)
}

// Falls back to the plain search when the detailed one does not work.
run_search :: proc(call: ^Call) -> Error {
	data := build_question(call) or_return
	answer, connected, err := ask_extension(call, call.command.ask.method, data)
	if err == nil {
		err = answer_error(answer)
	}
	if err == nil {
		return show_answer(call, data, answer)
	}
	if !connected {
		return err
	}
	plain := Json_Value {
		kind = .Object,
	}
	for name in ([?]string{"query", "limit", "scoreThreshold", "snapshotIds", "languages"}) {
		if value, found := json_get(data, name); found {
			set_path(&plain, name, value)
		}
	}
	results, _ := ask_extension(call, "searchSnapshots", plain) or_return
	json_field(&call.reply, "query", call.args[0])
	json_value(&call.reply, "results", results)
	json_field(&call.reply, "total", i64(len(results.items)))
	json_value(&call.reply, "options", plain)
	json_field(&call.reply, "enhanced", false)
	json_field(&call.reply, "fallback", true)
	return nil
}

run_index :: proc(call: ^Call) -> Error {
	if "all" in call.flags && "snapshots" in call.flags {
		return "Pass either --all or --snapshots, not both."
	}
	if text, given := call.flags["snapshots"]; given && len(split_list(text)) == 0 {
		return "Pass at least one id with --snapshots, or omit it to index every snapshot."
	}
	return run_ask(call)
}

@(private = "file")
run_batch_file :: proc(call: ^Call, method, list_name, default_concurrency, missing_id: string, defaults: Json_Value, counts: []string) -> Error {
	list := read_json_file(call, call.args[0]) or_return
	if list.kind != .List {
		return errorf("%s must hold a list of objects", call.args[0])
	}
	items := make([]Json_Value, len(list.items))
	for item, i in list.items {
		if item.kind != .Object {
			return errorf("Item %d of %s must be an object", i, call.args[0])
		}
		items[i].kind = .Object
		set_path(&items[i], "id", text_value(fmt.aprintf(missing_id, i)))
		merge_values(&items[i], defaults)
		merge_values(&items[i], item)
	}
	data := Json_Value {
		kind = .Object,
	}
	set_path(&data, list_name, {kind = .List, items = items})
	set_path(&data, "parallel", {kind = .False if "no-parallel" in call.flags else .True})
	number_flag(call, "concurrency") or_return
	set_path(&data, "maxConcurrency", {kind = .Number, text = call.flags["concurrency"] or_else default_concurrency})
	answer, _ := ask_extension(call, method, data) or_return
	if err := answer_error(answer); err != nil {
		// Part of it may have worked, so the answer is shown as well.
		call.failed = true
		json_value(&call.reply, "batchResults", answer)
		json_field(&call.reply, "error", err.(string))
		return nil
	}
	json_value(&call.reply, "batchResults", answer)
	json_begin(&call.reply, '{', "summary")
	for path in counts {
		value, found := get_path(answer, path)
		json_value(&call.reply, path[strings.last_index_byte(path, '.') + 1:], value if found else {kind = .Number, text = "0"})
	}
	json_end(&call.reply, '}')
	return nil
}

run_search_batch :: proc(call: ^Call) -> Error {
	defaults := json_parse(`{"searchMode":"semantic","limit":20,"scoreThreshold":0.65,"includeExplanations":true,"includeRelationships":true,"contextRadius":5,"filterCriteria":{}}`) or_return
	return run_batch_file(call, "batchSearch", "queries", "3", "query-%d", defaults, {"totalQueries", "successfulQueries", "failedQueries", "averageResponseTime"})
}

run_analyze_batch :: proc(call: ^Call) -> Error {
	return run_batch_file(call, "batchAnalyze", "operations", "5", "op-%d", {kind = .Object}, {"totalOperations", "successfulOperations", "failedOperations", "metadata.processingTime"})
}
