use std::io::{ErrorKind, Read, Result, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

pub struct Channel(UnixStream);

impl Channel {
    pub fn open(address: &str, timeout: Duration) -> Result<Channel> {
        let stream = UnixStream::connect(address)?;
        stream.set_write_timeout(Some(timeout))?;
        Ok(Channel(stream))
    }

    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        self.0.write_all(data)
    }

    /// Waits for something to arrive, for ever without a limit. The error is
    /// TimedOut when nothing came. Nothing at all means that the other side is
    /// gone.
    pub fn read(&mut self, into: &mut [u8], limit: Option<Duration>) -> Result<usize> {
        self.0.set_read_timeout(limit)?;
        loop {
            match self.0.read(into) {
                Err(err) if err.kind() == ErrorKind::Interrupted => {}
                Err(err) if err.kind() == ErrorKind::WouldBlock => {
                    return Err(ErrorKind::TimedOut.into());
                }
                other => return other,
            }
        }
    }
}
