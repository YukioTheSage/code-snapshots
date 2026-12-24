package codelapse

import "core:c"

// Experiment only: the same C library the Rust version uses.
foreign import ld "libdeflate.a"

@(default_calling_convention = "c")
foreign ld {
	libdeflate_alloc_compressor :: proc(level: c.int) -> rawptr ---
	libdeflate_deflate_compress :: proc(cc: rawptr, src: rawptr, n: c.size_t, dst: rawptr, cap: c.size_t) -> c.size_t ---
	libdeflate_deflate_compress_bound :: proc(cc: rawptr, n: c.size_t) -> c.size_t ---
	libdeflate_alloc_decompressor :: proc() -> rawptr ---
	libdeflate_deflate_decompress :: proc(d: rawptr, src: rawptr, n: c.size_t, dst: rawptr, cap: c.size_t, actual: ^c.size_t) -> c.int ---
}

@(thread_local)
ld_c: rawptr
@(thread_local)
ld_d: rawptr

ld_pack :: proc(out: ^[dynamic]u8, data: []u8) -> Maybe(int) {
	if ld_c == nil {ld_c = libdeflate_alloc_compressor(1)}
	resize(out, int(libdeflate_deflate_compress_bound(ld_c, len(data))))
	n := libdeflate_deflate_compress(ld_c, raw_data(data), len(data), raw_data(out^), len(out))
	resize(out, int(n))
	return nil if n > 0 else 1
}

ld_unpack :: proc(out: ^[dynamic]u8, stored: []u8, raw: int) -> Maybe(int) {
	if ld_d == nil {ld_d = libdeflate_alloc_decompressor()}
	resize(out, raw)
	n: c.size_t
	if libdeflate_deflate_decompress(ld_d, raw_data(stored), len(stored), raw_data(out^), len(out), &n) != 0 || int(n) != raw {return 1}
	return nil
}
