package worktree_prototype

import "core:bytes"
import "core:crypto/legacy/sha1"
import "core:encoding/endian"
import "core:os"
import "core:strings"

MODE_FILE :: 0o100644
MODE_EXEC :: 0o100755
MODE_LINK :: 0o120000
MODE_GITLINK :: 0o160000

Time_Stamp :: struct {
	sec, nsec: u32,
}

// The stat fields git keeps for each file, truncated to 32 bits as git does.
File_Stat :: struct {
	ctime, mtime:   Time_Stamp,
	dev, ino:       u32,
	uid, gid, size: u32,
}

Entry :: struct {
	path:   string,
	mode:   u32,
	offset: int, // of the entry in Index.data
	stat:   File_Stat,
}

Index :: struct {
	data:       []u8,
	entries:    []Entry,
	body_end:   int, // end of the last entry
	cache_tree: []u8, // the TREE extension, header included
}

SHA1_SIZE :: 20
HEADER_SIZE :: 12
ENTRY_FIXED_SIZE :: 62
FLAG_ASSUME_VALID :: 0x8000
FLAG_EXTENDED :: 0x4000
FLAG_STAGE :: 0x3000

// ok is false when the index uses a feature this prototype does not read:
// version 4, SHA-256, split or sparse index, conflicts, or per-file flags such
// as skip-worktree. The caller then lets git do the checkout.
read_index :: proc(git_dir, path: string) -> (index: Index, ok: bool) {
	if uses_sha256(git_dir) {
		return
	}
	data, err := os.read_entire_file(path, context.allocator)
	if err != nil || len(data) < HEADER_SIZE + SHA1_SIZE || string(data[:4]) != "DIRC" {
		return
	}
	version := be32(data, 4)
	if version != 2 && version != 3 {
		return
	}
	count := int(be32(data, 8))
	end := len(data) - SHA1_SIZE
	if count > end / ENTRY_FIXED_SIZE {
		return
	}
	entries := make([]Entry, count)
	at := HEADER_SIZE
	for &e in entries {
		if at + ENTRY_FIXED_SIZE > end {
			return
		}
		flags := u32(data[at + 60]) << 8 | u32(data[at + 61])
		if flags & (FLAG_ASSUME_VALID | FLAG_EXTENDED | FLAG_STAGE) != 0 {
			return
		}
		name := data[at + ENTRY_FIXED_SIZE:end]
		length := bytes.index_byte(name, 0)
		if length <= 0 {
			return
		}
		e = Entry {
			path   = string(name[:length]),
			mode   = be32(data, at + 24),
			offset = at,
			stat   = File_Stat {
				ctime = {be32(data, at), be32(data, at + 4)},
				mtime = {be32(data, at + 8), be32(data, at + 12)},
				dev   = be32(data, at + 16),
				ino   = be32(data, at + 20),
				uid   = be32(data, at + 28),
				gid   = be32(data, at + 32),
				size  = be32(data, at + 36),
			},
		}
		at += (ENTRY_FIXED_SIZE + length + 8) &~ 7
	}
	if at > end {
		return
	}
	index = Index{data = data, entries = entries, body_end = at}

	for at + 8 <= end {
		size := int(be32(data, at + 4))
		if at + 8 + size > end {
			return
		}
		switch string(data[at:at + 4]) {
		case "TREE":
			index.cache_tree = data[at:at + 8 + size]
		case "link", "sdir":
			return
		}
		at += 8 + size
	}
	return index, true
}

// Writes the source index with the new files' stat data. Entries we did not
// place keep zeroed stat data, which makes git look at them again.
write_index :: proc(index: ^Index, stats: []File_Stat, present: []bool, git_dir: string) -> os.Error {
	for e, i in index.entries {
		s := stats[i] if present[i] else File_Stat{}
		at := e.offset
		put32(index.data, at, s.ctime.sec)
		put32(index.data, at + 4, s.ctime.nsec)
		put32(index.data, at + 8, s.mtime.sec)
		put32(index.data, at + 12, s.mtime.nsec)
		put32(index.data, at + 16, s.dev)
		put32(index.data, at + 20, s.ino)
		put32(index.data, at + 28, s.uid)
		put32(index.data, at + 32, s.gid)
		put32(index.data, at + 36, s.size)
	}
	out := make([dynamic]u8, 0, len(index.data))
	append(&out, ..index.data[:index.body_end])
	append(&out, ..index.cache_tree)

	digest: [SHA1_SIZE]u8
	ctx: sha1.Context
	sha1.init(&ctx)
	sha1.update(&ctx, out[:])
	sha1.final(&ctx, digest[:])
	append(&out, ..digest[:])

	// Same protocol as git: write index.lock, then rename it into place.
	lock := join(git_dir, "index.lock")
	os.write_entire_file(lock, out[:]) or_return
	return os.rename(lock, join(git_dir, "index"))
}

uses_sha256 :: proc(git_dir: string) -> bool {
	common := git_dir
	if data, err := os.read_entire_file(join(git_dir, "commondir"), context.allocator); err == nil {
		common = join(git_dir, strings.trim_space(string(data)))
	}
	config, err := os.read_entire_file(join(common, "config"), context.allocator)
	return err != nil || strings.contains(strings.to_lower(string(config)), "objectformat")
}

be32 :: proc(data: []u8, at: int) -> u32 {
	return endian.unchecked_get_u32be(data[at:])
}

put32 :: proc(data: []u8, at: int, value: u32) {
	endian.unchecked_put_u32be(data[at:], value)
}
