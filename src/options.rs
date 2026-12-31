use std::ops::ControlFlow;
use std::time::SystemTime;

use crate::LocalTime;

/// How much an archive may unpack to. Both limits have to be given, since a
/// small archive can unpack to far more than a disk holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The most bytes that may be written to files. They are counted as they
    /// are produced, whatever sizes the archive declares.
    pub max_bytes: u64,
    /// The most files, folders and links there may be. Every entry of the
    /// archive counts, one that is skipped too, and so does every folder made
    /// because an entry lies in it. The report names each skipped entry, in up
    /// to 4096 bytes, so this bounds the memory a run takes too.
    pub max_files: u64,
}

pub(crate) type DecodeName<'a> = Box<dyn FnMut(&[u8]) -> Option<String> + 'a>;

pub(crate) type ReadLocalTime<'a> = Box<dyn FnMut(LocalTime) -> Option<SystemTime> + 'a>;

pub(crate) type Progress<'a> = Box<dyn FnMut(u64) -> ControlFlow<()> + 'a>;

/// How to unpack.
pub struct Options<'a> {
    pub(crate) limits: Limits,
    pub(crate) keep_completed_files: bool,
    pub(crate) skip_unreadable_entries: bool,
    pub(crate) progress: Option<Progress<'a>>,
    pub(crate) decode_name: Option<DecodeName<'a>>,
    pub(crate) read_local_time: Option<ReadLocalTime<'a>>,
    pub(crate) password: Option<Vec<u8>>,
}

impl<'a> Options<'a> {
    /// Options with these limits, which remove everything after a failure and
    /// report no progress.
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            keep_completed_files: false,
            skip_unreadable_entries: false,
            progress: None,
            decode_name: None,
            read_local_time: None,
            password: None,
        }
    }

    /// Whether files that were complete before a stop or a failure stay. A
    /// file that was only partly written is removed either way.
    #[must_use]
    pub fn keep_completed_files(mut self, keep: bool) -> Self {
        self.keep_completed_files = keep;
        self
    }

    /// Whether to go on without the entries of a zip that are known beforehand
    /// to be impossible to unpack: those in need of a password or of another
    /// one than was given, or of a compression or encryption method this library
    /// does not have. They are then among
    /// [`Report::skipped`](crate::Report::skipped). Otherwise the run fails with
    /// a list of them before it writes anything.
    ///
    /// A tar has no list of its entries, so this changes nothing for one.
    #[must_use]
    pub fn skip_unreadable_entries(mut self, skip: bool) -> Self {
        self.skip_unreadable_entries = skip;
        self
    }

    /// Unpacks the encrypted entries of a zip with `password`: those protected
    /// with ZipCrypto, which many programs call the legacy method, and with
    /// WinZip's AES. A tar and a gz file are never encrypted, so this changes
    /// nothing for them.
    ///
    /// The password is taken as bytes, because programs differ in how they
    /// turn one with characters outside ASCII into bytes: some use UTF-8, others
    /// the code page of the system. An app can try one after the other.
    ///
    /// Before anything is written, the password is checked against every
    /// encrypted entry. Where there are some it does not fit, the run fails with
    /// [`Error::WrongPassword`](crate::Error::WrongPassword) and their names. A
    /// zip can hold entries with different passwords. With
    /// [`skip_unreadable_entries`](Self::skip_unreadable_entries), those the
    /// password fits are unpacked and the others are among
    /// [`Report::skipped`](crate::Report::skipped); where it fits none, the run
    /// fails all the same, since that is most likely a typing mistake.
    ///
    /// By chance, a wrong password passes this check for one entry in 256 with
    /// ZipCrypto, and for one in 65,536 with AES. The content of the entry then
    /// turns out not to be valid, and the whole run fails with
    /// [`Error::WrongPasswordOrDamaged`](crate::Error::WrongPasswordOrDamaged).
    ///
    /// With [`skip_unreadable_entries`](Self::skip_unreadable_entries), and
    /// where the password does not fit some entry, the ZipCrypto entries it
    /// seems to fit are first unpacked without writing them. One whose content
    /// is not valid is skipped like the others, even if it is in fact damaged.
    /// An empty one shows nothing about the password, so where only such entries
    /// are left, the run fails with
    /// [`Error::WrongPassword`](crate::Error::WrongPassword). All that is
    /// unpacked for this check may not exceed [`Limits::max_bytes`] either. It is
    /// counted apart from what is written.
    ///
    /// ```no_run
    /// use std::fs::File;
    /// use justzip::{Error, Limits, Options};
    ///
    /// # fn main() -> Result<(), justzip::Error> {
    /// let limits = Limits { max_bytes: 10_000_000_000, max_files: 100_000 };
    /// let options = Options::new(limits).password("correct horse");
    /// match justzip::unpack_zip(File::open("secret.zip")?, "secret", options) {
    ///     Err(Error::WrongPassword { .. }) => println!("try again"),
    ///     result => println!("{:?}", result?.skipped()),
    /// }
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn password(mut self, password: impl Into<Vec<u8>>) -> Self {
        self.password = Some(password.into());
        self
    }

    /// Reads names that are not UTF-8 with `decode`, in a zip and in a tar.
    ///
    /// Older programs write names in the code page of the system they run on
    /// and do not say which. `decode` gets a whole path as the archive stores
    /// it, or the target of a link, and returns it as text, or `None` where it
    /// cannot read it. Without a decoder, and after `None`, a zip's name is
    /// read as code page 437 and a tar's is kept as bytes.
    ///
    /// A short name in another encoding can be valid UTF-8 by chance. It is
    /// then read as UTF-8.
    ///
    /// Where `decode` makes one text of two names that the archive stores
    /// differently, the first entry is kept and the later one is among
    /// [`Report::skipped`](crate::Report::skipped). A decoder that puts a
    /// replacement character in for what it cannot read does that easily.
    #[must_use]
    pub fn decode_names(mut self, decode: impl FnMut(&[u8]) -> Option<String> + 'a) -> Self {
        self.decode_name = Some(Box::new(decode));
        self
    }

    /// Asks `read` which moment is meant by a time of a zip that names no time
    /// zone.
    ///
    /// Some programs, Windows Explorer among them, store only the date and time
    /// that the clock of their computer showed. `read` gets each such time and
    /// returns the moment it stands for, or `None` where it cannot tell. Without
    /// `read`, and after `None`, the time is taken for UTC, so it is off by the
    /// zone's offset. A time that says which moment it is does not go to `read`.
    ///
    /// The app is asked for each time, since the offset of a zone with daylight
    /// saving time changes in the course of a year. A library for dates can
    /// convert the fields of [`LocalTime`] with the rules of a zone. For a zone
    /// whose offset is always the same, such as that of Korea, this is enough:
    ///
    /// ```
    /// use std::time::Duration;
    /// use justzip::{Limits, Options};
    ///
    /// const NINE_HOURS: Duration = Duration::from_secs(9 * 60 * 60);
    /// let limits = Limits { max_bytes: 10_000_000_000, max_files: 100_000 };
    /// let options = Options::new(limits)
    ///     .read_local_times(|time| time.as_utc().checked_sub(NINE_HOURS));
    /// ```
    ///
    /// A tar and a gz file store no such times, so this changes nothing for them.
    #[must_use]
    pub fn read_local_times(
        mut self,
        read: impl FnMut(LocalTime) -> Option<SystemTime> + 'a,
    ) -> Self {
        self.read_local_time = Some(Box::new(read));
        self
    }

    /// Calls `progress` again and again while unpacking, with the number of
    /// bytes of the archive read so far. Parts of a zip are read twice, so there
    /// the number can reach the length of the archive early. What is read to
    /// check a [`password`](Self::password) does not count: meanwhile `progress`
    /// is called with the same number again and again. Unpacking ends with
    /// [`Error::Stopped`](crate::Error::Stopped) once it returns
    /// [`ControlFlow::Break`].
    #[must_use]
    pub fn on_progress(mut self, progress: impl FnMut(u64) -> ControlFlow<()> + 'a) -> Self {
        self.progress = Some(Box::new(progress));
        self
    }
}

impl std::fmt::Debug for Options<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Options")
            .field("limits", &self.limits)
            .field("keep_completed_files", &self.keep_completed_files)
            .field("skip_unreadable_entries", &self.skip_unreadable_entries)
            .finish_non_exhaustive()
    }
}
