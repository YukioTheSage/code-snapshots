//! The way to a running VS Code: a socket, or a named pipe on Windows. Both
//! have the same three functions: open, read with a time limit, and write.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::Channel;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::Channel;
