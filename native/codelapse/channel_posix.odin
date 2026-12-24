#+build linux, darwin
package codelapse

import "core:c"
import "core:sys/posix"

Channel :: struct {
	fd: posix.FD,
}

open_channel :: proc(channel: ^Channel, address: string, timeout_ms: int) -> bool {
	name: posix.sockaddr_un
	if len(address) >= len(name.sun_path) {
		return false
	}
	name.sun_family = .UNIX
	for i in 0 ..< len(address) {
		name.sun_path[i] = c.char(address[i])
	}
	channel.fd = posix.socket(.UNIX, .STREAM)
	if channel.fd < 0 {
		return false
	}
	survive_closed_pipes()
	if posix.connect(channel.fd, (^posix.sockaddr)(&name), size_of(name)) != .OK {
		posix.close(channel.fd)
		return false
	}
	return true
}

close_channel :: proc(channel: ^Channel) {
	posix.close(channel.fd)
}

write_channel :: proc(channel: ^Channel, data: []u8) -> bool {
	return write_all(channel.fd, data) == .None
}

// waited says that there is nothing yet; a negative timeout waits for ever.
read_channel :: proc(channel: ^Channel, into: []u8, timeout_ms: int) -> (n: int, waited: bool) {
	wait := posix.pollfd {
		fd     = channel.fd,
		events = {.IN},
	}
	switch posix.poll(&wait, 1, c.int(timeout_ms)) {
	case 0:
		return 0, true
	case -1:
		return 0, posix.errno() == .EINTR
	}
	n = int(posix.read(channel.fd, raw_data(into), len(into)))
	return n, n < 0 && posix.errno() == .EINTR
}
