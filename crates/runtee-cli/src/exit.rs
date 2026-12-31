//! Exit codes of runtee itself. The command's own code is always passed on unchanged.

#![forbid(unsafe_code)]

/// Why runtee could not do its job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The command line makes no sense.
    Usage,
    /// A safety rule or a configuration file stands in the way.
    Refused,
    /// The operating system did not cooperate.
    Internal,
}

impl Kind {
    pub(crate) const fn code(self) -> u8 {
        match self {
            Self::Usage => 2,
            Self::Refused => 3,
            Self::Internal => 125,
        }
    }

    /// The name used in JSON.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Usage => "usage",
            Self::Refused => "refused",
            Self::Internal => "internal",
        }
    }
}

/// An error on its way to the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Failure {
    pub(crate) kind: Kind,
    pub(crate) message: String,
}

pub(crate) type Result<T> = std::result::Result<T, Failure>;

impl Failure {
    pub(crate) fn usage(message: impl Into<String>) -> Self {
        Self {
            kind: Kind::Usage,
            message: message.into(),
        }
    }

    pub(crate) fn refused(message: impl Into<String>) -> Self {
        Self {
            kind: Kind::Refused,
            message: message.into(),
        }
    }
}

impl From<runtee_core::Error> for Failure {
    fn from(error: runtee_core::Error) -> Self {
        let kind = match error {
            runtee_core::Error::Refused(_) => Kind::Refused,
            _ => Kind::Internal,
        };
        let message = error.to_string();
        Self { kind, message }
    }
}
