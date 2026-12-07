use std::fmt;

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    NotAvailable,
    InvalidArgument,
    InProgress,
    NoActivity,
    FileNotFound,
    Backend,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", .kind.message())]
pub struct ShareError {
    kind: ErrorKind,
    status: Option<i64>,
}

impl ShareError {
    pub fn new(kind: ErrorKind) -> Self {
        Self { kind, status: None }
    }

    #[must_use]
    pub fn with_status(mut self, status: i64) -> Self {
        self.status = Some(status);
        self
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    pub fn status(&self) -> Option<i64> {
        self.status
    }

    pub fn code(&self) -> &'static str {
        self.kind.code()
    }

    pub fn message(&self) -> &'static str {
        self.kind.message()
    }
}

impl ErrorKind {
    pub fn code(self) -> &'static str {
        match self {
            ErrorKind::NotAvailable => "ERR_SHARE_NOT_AVAILABLE",
            ErrorKind::InvalidArgument => "ERR_SHARE_INVALID_ARGUMENT",
            ErrorKind::InProgress => "ERR_SHARE_IN_PROGRESS",
            ErrorKind::NoActivity => "ERR_SHARE_NO_ACTIVITY",
            ErrorKind::FileNotFound => "ERR_SHARE_FILE_NOT_FOUND",
            ErrorKind::Backend => "ERR_SHARE_BACKEND",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            ErrorKind::NotAvailable => "No share sheet is available on this device.",
            ErrorKind::InvalidArgument => {
                "Give the share a text, a URI or files, and plain file paths, not URIs."
            }
            ErrorKind::InProgress => "Another share sheet is already up. Wait for it to finish.",
            ErrorKind::NoActivity => "There is no screen to show the share sheet on right now.",
            ErrorKind::FileNotFound => "A file the share lists does not exist. Stage it first.",
            ErrorKind::Backend => "The platform's share service failed.",
        }
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}
