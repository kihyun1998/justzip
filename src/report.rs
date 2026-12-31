use std::borrow::Cow;
use std::fmt;
use std::path::{Path, PathBuf};

/// A name in an archive: the bytes the archive stores, in whatever encoding its
/// maker used, or UTF-8 where the name was decoded (see
/// [`Options::decode_names`](crate::Options::decode_names)). Where `\` in a zip
/// was read as `/`, it has `/`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct EntryName(Vec<u8>);

impl EntryName {
    pub(crate) fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self(bytes.into())
    }

    /// The bytes as stored, or in UTF-8 where the name was decoded.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// The name as text, with U+FFFD in place of bytes that are not UTF-8.
    pub fn to_string_lossy(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.0)
    }
}

impl fmt::Display for EntryName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_string_lossy())
    }
}

impl fmt::Debug for EntryName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.to_string_lossy(), f)
    }
}

/// What was unpacked differently from how the archive has it.
#[derive(Debug, Default)]
pub struct Report {
    pub(crate) skipped: Vec<Skipped>,
    pub(crate) renamed: Vec<Renamed>,
    pub(crate) converted: Vec<Converted>,
}

impl Report {
    /// The entries that were not unpacked.
    pub fn skipped(&self) -> &[Skipped] {
        &self.skipped
    }

    /// The entries that were written under another name.
    pub fn renamed(&self) -> &[Renamed] {
        &self.renamed
    }

    /// The entries of a tar that were unpacked as regular files because their
    /// type is not known. What they were meant to be is lost, so an app may
    /// want to say so.
    pub fn converted(&self) -> &[Converted] {
        &self.converted
    }
}

/// An entry that was not unpacked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub(crate) name: EntryName,
    pub(crate) reason: SkipReason,
}

impl Skipped {
    /// The entry's path in the archive.
    pub fn name(&self) -> &EntryName {
        &self.name
    }

    /// Why it was not unpacked.
    pub fn reason(&self) -> SkipReason {
        self.reason
    }
}

/// Why an entry was not unpacked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SkipReason {
    /// A link that points outside the destination, or that passes through too
    /// many links to tell.
    LinkOutside,
    /// A hard link to a file that was not unpacked.
    LinkTargetMissing,
    /// A link the system refused to create, or whose target is empty or over
    /// 4096 bytes long.
    LinkRefused,
    /// A device or a socket, and in a tar also a pipe, a part of a file split over
    /// volumes or an access list.
    Special,
    /// Something else that was unpacked is in its place: an entry with another
    /// name that the file system takes for the same, or that is read as the same
    /// text, a folder that is not empty, or a file where a folder is needed.
    NameTaken,
    /// It is encrypted, and there is no password.
    PasswordRequired,
    /// It is encrypted, and the password does not fit it. With ZipCrypto it can
    /// also be damaged, see [`Options::password`](crate::Options::password).
    WrongPassword,
    /// It uses a compression method other than stored, DEFLATE and Deflate64.
    UnsupportedMethod,
    /// It uses PKWARE's strong encryption, or a kind of WinZip's AES that is not
    /// known.
    UnsupportedEncryption,
}

/// An entry that was written under another name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renamed {
    pub(crate) name: EntryName,
    pub(crate) path: PathBuf,
    pub(crate) reason: RenameReason,
}

impl Renamed {
    /// The entry's path in the archive.
    pub fn name(&self) -> &EntryName {
        &self.name
    }

    /// Where it was written, relative to the destination.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Why its name could not be kept. Where several reasons apply, the first
    /// that was found.
    pub fn reason(&self) -> RenameReason {
        self.reason
    }
}

/// Why the current system cannot store a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RenameReason {
    /// It holds a character that is not allowed.
    Character,
    /// It is the name of a device, such as `CON`.
    Reserved,
    /// It ends in a dot or a space.
    TrailingDotOrSpace,
    /// It is not valid UTF-8.
    NotUtf8,
}

/// An entry of a tar whose type is not known, and which was unpacked as a
/// regular file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converted {
    pub(crate) name: EntryName,
    pub(crate) type_flag: u8,
}

impl Converted {
    /// The entry's path in the archive.
    pub fn name(&self) -> &EntryName {
        &self.name
    }

    /// Its type as the tar stores it: the `typeflag` field of the header.
    pub fn type_flag(&self) -> u8 {
        self.type_flag
    }
}
