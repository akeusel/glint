use std::fmt;

/// Error type shared by the transport, the drivers and the app.
#[derive(Debug)]
pub enum Error {
    /// OS-level I/O failure (device unplugged, access denied…).
    Io(std::io::Error),
    /// The device answered something we did not expect.
    Protocol(String),
    /// The device did not answer in time.
    Timeout,
    /// No matching device or interface was found.
    NotFound,
    /// The device does not support the requested operation.
    Unsupported(String),
    /// Refused by a safety policy before reaching the hardware.
    Forbidden(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub fn protocol(msg: impl Into<String>) -> Self {
        Self::Protocol(msg.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Protocol(m) => write!(f, "protocol error: {m}"),
            Self::Timeout => f.write_str("device did not answer in time"),
            Self::NotFound => f.write_str("device not found"),
            Self::Unsupported(m) => write!(f, "unsupported: {m}"),
            Self::Forbidden(m) => write!(f, "refused by safety policy: {m}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
