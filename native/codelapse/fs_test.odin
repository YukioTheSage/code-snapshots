package codelapse

import "core:os"
import "core:strings"
import "core:testing"

// Run with: odin test .

@(test)
overwrite_only_touches_the_expected_file :: proc(t: ^testing.T) {
	context.allocator = context.temp_allocator
	dir, dir_err := os.make_directory_temp("", "codelapse-*", context.allocator)
	testing.expect(t, dir_err == nil)
	dir, _ = strings.replace_all(dir, "\\", "/")
	defer os.remove_all(dir)
	path := strings.concatenate({dir, "/file"})
	text :: proc(path: string) -> string {
		data, _, _ := fs_read(path)
		return string(data)
	}

	testing.expect_value(t, fs_create(path, transmute([]u8)string("first version"), 0, .None), Fs_Error.None)
	seen, _ := fs_lstat(path)

	// Someone else saves the file after it was looked at.
	testing.expect_value(t, fs_write(path, transmute([]u8)string("an edit nobody saved"), 0, .None), Fs_Error.None)
	result, err := fs_overwrite(path, transmute([]u8)string("restored"), seen, .Batch)
	testing.expect_value(t, result, Overwrite.Changed)
	testing.expect_value(t, err, Fs_Error.None)
	testing.expect_value(t, text(path), "an edit nobody saved")

	// Shorter and longer content both replace all of the old.
	for content in ([?]string{"short", "content that is longer than before", ""}) {
		seen, _ = fs_lstat(path)
		result, err = fs_overwrite(path, transmute([]u8)content, seen, .Batch)
		testing.expect_value(t, result, Overwrite.Done)
		testing.expect_value(t, err, Fs_Error.None)
		testing.expect_value(t, text(path), content)
	}
	testing.expect_value(t, fs_finish_batch(strings.concatenate({dir, "/flush"})), Fs_Error.None)

	// A second name must keep the old content.
	testing.expect(t, os.link(path, strings.concatenate({dir, "/second"})) == nil)
	seen, _ = fs_lstat(path)
	result, _ = fs_overwrite(path, transmute([]u8)string("restored"), seen, .Batch)
	testing.expect_value(t, result, Overwrite.Not_Possible)
	testing.expect_value(t, text(path), "")
}
