package codelapse

import "core:c"
import "core:c/libc"
import "core:fmt"
import "core:strconv"
import "core:strings"
import "core:time"

now_ms :: proc() -> i64 {
	return time.to_unix_nanoseconds(time.now()) / 1_000_000
}

// 2026-01-31T09:30:00.000Z
iso_date :: proc(ms: i64) -> string {
	moment := time.from_nanoseconds(ms * 1_000_000)
	year, month, day := time.date(moment)
	hour, minute, second := time.clock_from_time(moment)
	return fmt.aprintf("%04d-%02d-%02dT%02d:%02d:%02d.%03dZ", year, int(month), day, hour, minute, second, ms %% 1000)
}

// Reads a date people type: "2d" for two days ago, "today", "now", or an ISO
// date. As in JavaScript, a day alone is in UTC, and a time without a zone is
// local. The API may also give milliseconds since 1970. at_end makes a day count to its end.
parse_date :: proc(typed: string, at_end := false) -> (ms: i64, err: Error) {
	DAY_MS :: 24 * 3_600_000
	bad := errorf("Invalid date %q. Use \"1h\", \"2d\", \"1w\", \"3m\" or \"1y\" for a time ago, \"today\", or a date such as 2026-01-31.", typed)
	text := strings.to_lower(strings.trim_space(typed))
	if text == "now" || (text == "today" && at_end) {
		return now_ms(), nil
	}
	if text == "" {
		return 0, bad
	}
	if milliseconds, ok := strconv.parse_i64_of_base(text, 10); ok && len(text) >= 12 && milliseconds < 1 << 53 {
		return milliseconds, nil
	}
	now := libc.time_t(now_ms() / 1000)
	local := libc.localtime(&now)
	if local == nil {
		return 0, "The system does not know the local time"
	}
	day := local^
	if text == "today" {
		day.tm_hour, day.tm_min, day.tm_sec = 0, 0, 0
		day.tm_isdst = -1
		return i64(libc.mktime(&day)) * 1000, nil
	}
	if amount, ok := strconv.parse_uint(text[:len(text) - 1], 10); ok && amount <= 100_000 {
		amount := c.int(amount)
		switch text[len(text) - 1] {
		case 'h':
			return now_ms() - i64(amount) * 3_600_000, nil
		case 'd':
			day.tm_mday -= amount
		case 'w':
			day.tm_mday -= amount * 7
		case 'm':
			day.tm_mon -= amount
		case 'y':
			day.tm_year -= amount
		case:
			return 0, bad
		}
		day.tm_isdst = -1
		return i64(libc.mktime(&day)) * 1000 + now_ms() % 1000, nil
	}

	full := strings.to_upper(text)
	if len(full) == 10 {
		full = strings.concatenate({full, "T00:00:00Z"})
	}
	if len(full) < 16 || full[10] != 'T' {
		return 0, bad
	}
	zone := strings.last_index_any(full[11:], "Z+-") >= 0
	if len(full) == 16 {
		full = strings.concatenate({full, ":00"})
	}
	moment, used := time.iso8601_to_time_utc(full if zone else strings.concatenate({full, "Z"}))
	if used == 0 || used != len(full) + int(!zone) {
		return 0, bad
	}
	ms = time.to_unix_nanoseconds(moment) / 1_000_000
	if !zone {
		year, month, month_day := time.date(moment)
		hour, minute, second := time.clock_from_time(moment)
		typed_time := libc.tm {
			tm_year  = c.int(year - 1900),
			tm_mon   = c.int(month) - 1,
			tm_mday  = c.int(month_day),
			tm_hour  = c.int(hour),
			tm_min   = c.int(minute),
			tm_sec   = c.int(second),
			tm_isdst = -1,
		}
		ms = i64(libc.mktime(&typed_time)) * 1000 + ms %% 1000
	}
	if len(text) == 10 && at_end {
		ms += DAY_MS - 1
	}
	return ms, nil
}
