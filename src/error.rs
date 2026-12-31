use std::fmt;
use std::io;
use std::path::PathBuf;

use crate::report::{EntryName, Skipped};

/// Why unpacking failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// Something already exists where the destination was to be made. It was
    /// left as it is.
    #[non_exhaustive]
    DestinationExists {
        /// The destination the app named.
        path: PathBuf,
    },
    /// An entry's path leaves the destination.
    #[non_exhaustive]
    UnsafePath {
        /// The path in the archive.
        name: EntryName,
    },
    /// The archive holds more than the app allows.
    #[non_exhaustive]
    LimitReached {
        /// Which of the two limits it was.
        limit: Limit,
    },
    /// The app's progress callback asked to stop.
    Stopped,
    /// Entries of a zip are encrypted. Nothing was written.
    ///
    /// Where other entries cannot be unpacked for another reason,
    /// [`Error::UnsupportedEntries`] follows once the right password is there.
    #[non_exhaustive]
    PasswordRequired {
        /// The encrypted entries, in the order of the archive.
        entries: Vec<EntryName>,
    },
    /// The password does not fit all encrypted entries of a zip. Nothing was
    /// written.
    #[non_exhaustive]
    WrongPassword {
        /// The entries it does not fit, in the order of the archive.
        entries: Vec<EntryName>,
    },
    /// The password seemed to fit an encrypted entry of a zip, and then its
    /// content was not valid. The entry was not unpacked.
    ///
    /// Either the entry is damaged or the password is wrong after all: what a
    /// zip stores to check a password lets a wrong one through by chance, one in
    /// 256 with ZipCrypto and one in 65,536 with AES.
    #[non_exhaustive]
    WrongPasswordOrDamaged {
        /// The entry.
        name: EntryName,
        /// What was wrong, for a log rather than for a user.
        detail: &'static str,
    },
    /// Entries of a zip use a compression or encryption method this library
    /// does not have. Nothing was written.
    #[non_exhaustive]
    UnsupportedEntries {
        /// Those entries, in the order of the archive, each with the reason.
        entries: Vec<Skipped>,
    },
    /// The archive is truncated or its content is not valid.
    #[non_exhaustive]
    Damaged {
        /// What was wrong, for a log rather than for a user.
        detail: &'static str,
    },
    /// The archive uses a feature this library does not read.
    #[non_exhaustive]
    Unsupported {
        /// Which feature, for a log rather than for a user.
        detail: &'static str,
    },
    /// Reading the archive or writing a file failed.
    Io(io::Error),
    /// Unpacking failed, and then what it had made could not all be removed.
    #[non_exhaustive]
    LeftBehind {
        /// Why unpacking failed.
        cause: Box<Error>,
        /// What is still on the disk.
        path: PathBuf,
        /// Why it could not be removed.
        source: io::Error,
    },
}

/// A limit in [`Limits`](crate::Limits).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Limit {
    /// [`Limits::max_bytes`](crate::Limits::max_bytes).
    Bytes,
    /// [`Limits::max_files`](crate::Limits::max_files).
    Files,
}

impl Error {
    pub(crate) fn damaged(detail: &'static str) -> Self {
        Self::Damaged { detail }
    }

    pub(crate) fn unsupported(detail: &'static str) -> Self {
        Self::Unsupported { detail }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DestinationExists { path } => {
                write!(f, "the destination already exists: {}", path.display())
            }
            Self::UnsafePath { name } => write!(f, "a path leaves the destination: {name}"),
            Self::LimitReached {
                limit: Limit::Bytes,
            } => f.write_str("the size limit was reached"),
            Self::LimitReached {
                limit: Limit::Files,
            } => f.write_str("the file count limit was reached"),
            Self::Stopped => f.write_str("stopped by the app"),
            Self::PasswordRequired { entries } => {
                write!(f, "{} encrypted entries need a password", entries.len())
            }
            Self::WrongPassword { entries } => {
                write!(
                    f,
                    "the password does not fit {} encrypted entries",
                    entries.len()
                )
            }
            Self::WrongPasswordOrDamaged { name, detail } => {
                write!(f, "wrong password, or {name} is damaged: {detail}")
            }
            Self::UnsupportedEntries { entries } => {
                write!(
                    f,
                    "{} entries use a method that is not supported",
                    entries.len()
                )
            }
            Self::Damaged { detail } => write!(f, "the archive is damaged: {detail}"),
            Self::Unsupported { detail } => write!(f, "not supported: {detail}"),
            Self::Io(error) => write!(f, "input/output failed: {error}"),
            Self::LeftBehind {
                cause,
                path,
                source,
            } => {
                write!(
                    f,
                    "{cause}; {} could not be removed: {source}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::LeftBehind { cause, .. } => Some(cause),
            _ => None,
        }
    }
}
