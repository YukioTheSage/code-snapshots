package codelapse

// Experiment only: the journal through the program's own JSON writer instead
// of core:encoding/json. Same content.
journal_json :: proc(journal: Journal) -> []u8 {
	state :: proc(j: ^Json, name: string, s: File_State) {
		json_begin(j, '{', name)
		json_field(j, "kind", i64(s.kind))
		if s.hash != "" {json_field(j, "hash", s.hash)}
		if s.mode != 0 {json_field(j, "mode", i64(s.mode))}
		json_end(j, '}')
	}
	changes :: proc(j: ^Json, name: string, list: []Change) {
		json_begin(j, '[', name)
		for change in list {
			json_begin(j, '{')
			json_field(j, "path", change.path)
			state(j, "before", change.before)
			state(j, "after", change.after)
			json_end(j, '}')
		}
		json_end(j, ']')
	}
	j: Json
	json_begin(&j, '{')
	json_field(&j, "target", journal.target)
	json_begin(&j, '{', "previous")
	json_field(&j, "id", journal.previous.id)
	json_field(&j, "sequence", journal.previous.sequence)
	json_end(&j, '}')
	changes(&j, "deletes", journal.deletes)
	changes(&j, "writes", journal.writes)
	json_begin(&j, '[', "created")
	for folder in journal.created {
		json_begin(&j, '{')
		json_field(&j, "path", folder.path)
		json_field(&j, "hash", folder.hash)
		json_end(&j, '}')
	}
	json_end(&j, ']')
	json_field(&j, "folders", journal.folders)
	if journal.head != "" {json_field(&j, "head", journal.head)}
	json_end(&j, '}')
	return j.out.buf[:]
}
