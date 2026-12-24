package codelapse

import "core:strings"
import "core:time"
import win "core:sys/windows"

Channel :: struct {
	handle: win.HANDLE,
}

PIPE_START :: `\\.\pipe\`

open_channel :: proc(channel: ^Channel, address: string, timeout_ms: int) -> bool {
	ERROR_PIPE_BUSY :: 231
	SECURITY_IDENTIFICATION :: 0x00010000
	// Anything else could be a server elsewhere, to which Windows would try
	// to sign in. The file with the address may come with a repository.
	if !strings.has_prefix(address, PIPE_START) || strings.contains(address[len(PIPE_START):], `\`) {
		return false
	}
	name := win.utf8_to_wstring(address)
	for _ in 0 ..< 10 {
		channel.handle = win.CreateFileW(name, win.GENERIC_READ | win.GENERIC_WRITE, 0, nil, win.OPEN_EXISTING, win.SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION, nil)
		if channel.handle != win.INVALID_HANDLE_VALUE {
			return true
		}
		if win.GetLastError() != ERROR_PIPE_BUSY || !win.WaitNamedPipeW(name, u32(max(timeout_ms / 10, 1))) {
			return false
		}
	}
	return false
}

close_channel :: proc(channel: ^Channel) {
	win.CloseHandle(channel.handle)
}

write_channel :: proc(channel: ^Channel, data: []u8) -> bool {
	rest := data
	for len(rest) > 0 {
		n: u32
		if !win.WriteFile(channel.handle, raw_data(rest), u32(min(len(rest), 1 << 20)), &n, nil) || n == 0 {
			return false
		}
		rest = rest[n:]
	}
	return true
}

// waited says that there is nothing yet; a negative timeout waits for ever.
read_channel :: proc(channel: ^Channel, into: []u8, timeout_ms: int) -> (n: int, waited: bool) {
	started := time.tick_now()
	pause := u32(0)
	for {
		ready: u32
		if !win.PeekNamedPipe(channel.handle, nil, 0, nil, &ready, nil) {
			return 0, false
		}
		if ready > 0 {
			got: u32
			if !win.ReadFile(channel.handle, raw_data(into), u32(len(into)), &got, nil) {
				return 0, false
			}
			return int(got), false
		}
		if timeout_ms >= 0 && time.tick_since(started) >= time.Duration(timeout_ms) * time.Millisecond {
			return 0, true
		}
		win.Sleep(pause)
		pause = min(pause + 1, 15)
	}
}
