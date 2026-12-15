//! The one error type. Messages never carry tokens, SDP or response bodies.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No connection: DNS, TLS, timeout, or a closed socket.
    Net(String),
    /// A service refused. `code` is its short error code, or empty.
    Http { status: u16, code: String },
    /// The saved login is no longer valid.
    SignInAgain(String),
    /// An answer with an unexpected shape.
    Protocol(String),
    /// Something the user asked for cannot be done. The text says what to do instead.
    Invalid(String),
    /// A Windows call or a file operation failed.
    Os { call: &'static str, code: u32 },
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Net(m) => write!(f, "network problem: {m}"),
            Error::Http { status, code } if code.is_empty() => write!(f, "the service answered HTTP {status}"),
            Error::Http { status, code } => write!(f, "the service answered HTTP {status} ({code})"),
            Error::SignInAgain(m) => write!(f, "sign in again: {m}"),
            Error::Protocol(m) => write!(f, "unexpected answer: {m}"),
            Error::Invalid(m) => write!(f, "{m}"),
            Error::Os { call, code } => write!(f, "{call} failed with code {code:#x}"),
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// Keeps the operating system's code of a failed file operation.
    pub fn io(call: &'static str, error: &std::io::Error) -> Error {
        Error::Os { call, code: error.raw_os_error().unwrap_or(0) as u32 }
    }
}
