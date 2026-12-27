//! Small things every part of the program needs.

use crate::path::from_system;
use std::fmt::Display;
use std::process::{Command, Stdio};
use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

static SILENT: AtomicBool = AtomicBool::new(false);

/// Stops warn from printing, for --silent.
pub fn be_silent() {
    SILENT.store(true, Ordering::Relaxed);
}

/// Tells about something that does not stop the command.
pub fn warn(text: impl Display) {
    if !SILENT.load(Ordering::Relaxed) {
        eprintln!("{text}");
    }
}

pub fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Starts the threads that rayon shares work between. Commands that have
/// nothing to share do not call this and start faster. Drives do not get
/// quicker with more than 8.
pub fn start_threads() {
    static START: Once = Once::new();
    START.call_once(|| {
        // It fails only when there is a pool already, which then does the work.
        let _ = rayon::ThreadPoolBuilder::new()
            .num_threads(cores().min(8))
            .build_global();
    });
}

/// Takes something large apart on another thread. A command does not wait for
/// it, and the program can end before it is done.
pub fn drop_later(value: impl Send + 'static) {
    rayon::spawn(move || drop(value));
}

/// Starts this program again in a folder with these arguments, and does not wait for it.
pub fn run_later(folder: &str, args: &[&str]) -> std::io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(args)
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::fs::detach(&mut command);
    let mut child = command.spawn()?;
    // This program may go on for long, and then has to take note of the end.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// The home folder of the user.
pub fn home() -> Option<String> {
    let home = std::env::home_dir()?;
    let home = from_system(home.to_str()?);
    let home = home.trim_end_matches('/');
    (!home.is_empty()).then(|| home.to_owned())
}

fn since_1970() -> Duration {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
}

pub fn now_ms() -> i64 {
    since_1970().as_millis() as i64
}

pub fn now_ns() -> i64 {
    since_1970().as_nanos() as i64
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        text.push(DIGITS[usize::from(b >> 4)] as char);
        text.push(DIGITS[usize::from(b & 15)] as char);
    }
    text
}

pub fn random_hex<const N: usize>() -> String {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the system gives no random numbers");
    hex(&bytes)
}

/// The end of a list for people: the first few, and how many more there are.
pub fn name_some(items: &[String]) -> String {
    const SHOWN: usize = 5;
    let text = items[..items.len().min(SHOWN)].join(", ");
    match items.len().checked_sub(SHOWN) {
        Some(more @ 1..) => format!("{text} and {more} more"),
        _ => text,
    }
}

/// The crash tests make the program stop dead at the nth crash point, or
/// report an error at the nth fail point, to prove that the next command can
/// recover. Other builds contain none of this.
#[cfg(feature = "crash-test")]
mod crash {
    use std::sync::LazyLock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub struct Countdown(LazyLock<usize>, AtomicUsize);

    pub static CRASH: Countdown = Countdown(
        LazyLock::new(|| read("CODELAPSE_CRASH_AT")),
        AtomicUsize::new(1),
    );
    pub static FAIL: Countdown = Countdown(
        LazyLock::new(|| read("CODELAPSE_FAIL_AT")),
        AtomicUsize::new(1),
    );

    fn read(name: &str) -> usize {
        std::env::var(name)
            .ok()
            .and_then(|text| text.parse().ok())
            .unwrap_or(0)
    }

    impl Countdown {
        pub fn is_now(&self) -> bool {
            self.1.fetch_add(1, Ordering::SeqCst) == *self.0
        }
    }
}

#[inline(always)]
pub fn crash_point() {
    #[cfg(feature = "crash-test")]
    if crash::CRASH.is_now() {
        std::process::exit(99);
    }
}

/// The same in the middle of a step that is made of many: half of it is done first.
#[inline(always)]
pub fn crash_halfway(_half: impl FnOnce()) {
    #[cfg(feature = "crash-test")]
    if crash::CRASH.is_now() {
        _half();
        std::process::exit(99);
    }
}

#[inline(always)]
pub fn fail_point() -> bool {
    #[cfg(feature = "crash-test")]
    return crash::FAIL.is_now();
    #[cfg(not(feature = "crash-test"))]
    false
}
