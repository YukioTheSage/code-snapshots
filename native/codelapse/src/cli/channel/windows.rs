use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;
use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
use windows_sys::Win32::System::Pipes::{PeekNamedPipe, WaitNamedPipeW};

pub struct Channel(File);

impl Channel {
    pub fn open(address: &str, timeout: Duration) -> Result<Channel> {
        // Anything else could be a server elsewhere, to which Windows would
        // try to sign in. The file with the address may come with a repository.
        let name = address.strip_prefix(r"\\.\pipe\");
        if name.is_none_or(|name| name.contains(['\\', '/'])) {
            return Err(ErrorKind::InvalidInput.into());
        }
        const TRIES: u32 = 10;
        let mut options = OpenOptions::new();
        // The other side may ask who this is, but not act as them.
        options
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION);
        let wide: Vec<u16> = address.encode_utf16().chain([0]).collect();
        let wait = (timeout / TRIES)
            .as_millis()
            .clamp(1, u128::from(u32::MAX - 1)) as u32;
        for _ in 1..TRIES {
            match options.open(address) {
                Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    // SAFETY: wide ends with a zero.
                    if unsafe { WaitNamedPipeW(wide.as_ptr(), wait) } == 0 {
                        return Err(Error::last_os_error());
                    }
                }
                other => return other.map(Channel),
            }
        }
        options.open(address).map(Channel)
    }

    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        self.0.write_all(data)
    }

    /// Waits for something to arrive, for ever without a limit. The error is
    /// TimedOut when nothing came. Nothing at all means that the other side is
    /// gone.
    pub fn read(&mut self, into: &mut [u8], limit: Option<Duration>) -> Result<usize> {
        const LONGEST_PAUSE: Duration = Duration::from_millis(15);
        let started = Instant::now();
        let mut pause = Duration::ZERO;
        // A read cannot be given a time limit, so it starts only when there is
        // something.
        while self.waiting()? == 0 {
            if limit.is_some_and(|limit| started.elapsed() >= limit) {
                return Err(ErrorKind::TimedOut.into());
            }
            std::thread::sleep(pause);
            pause = (pause + Duration::from_millis(1)).min(LONGEST_PAUSE);
        }
        self.0.read(into)
    }

    /// How many bytes have arrived.
    fn waiting(&self) -> Result<u32> {
        let mut ready = 0;
        // SAFETY: the handle is open for as long as self is, and only ready is
        // written to.
        let ok = unsafe {
            PeekNamedPipe(
                self.0.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut ready,
                null_mut(),
            )
        };
        if ok == 0 {
            Err(Error::last_os_error())
        } else {
            Ok(ready)
        }
    }
}
