use std::io::{Read, Seek};
use std::path::Path;
use std::time::SystemTime;

use crate::destination::{Budget, Folder, SingleFile};
use crate::encoding::NameReader;
use crate::gzip::Gzip;
use crate::options::Progress;
use crate::stream::{ByteStream, Source};
use crate::tar::{self, Entry, Kind, Piece, Tar};
use crate::time::LocalTimes;
use crate::zip::{self, Zip};
use crate::{EntryName, Error, Limits, Options, Report, SkipReason, Skipped};

const ZEROS_AT_ONCE: u64 = 1024 * 1024;

/// What a gz file holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GzContent {
    /// A tar, for [`unpack_tar_gz`].
    Tar,
    /// Anything else, for [`unpack_gz`].
    File,
}

/// What can be learnt about a gz file before unpacking it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GzInfo {
    content: GzContent,
    original_name: Option<EntryName>,
}

impl GzInfo {
    /// Whether it holds a tar. The content decides, not the file's name: it is
    /// a tar when it starts with a tar header whose checksum is right.
    pub fn content(&self) -> GzContent {
        self.content
    }

    /// The name of the file that was compressed, where the gz file stores it.
    /// The archive's maker chose it, so check it before using it in a path.
    pub fn original_name(&self) -> Option<&EntryName> {
        self.original_name.as_ref()
    }
}

/// Reads the start of a gz file to tell what it holds.
///
/// It reads from `archive`, so open the file again, or go back to its start,
/// before unpacking it.
pub fn inspect_gz(archive: impl Read) -> Result<GzInfo, Error> {
    let mut gzip = Gzip::new(archive, None)?;
    let content = if tar::starts_with_tar(&mut gzip)? {
        GzContent::Tar
    } else {
        GzContent::File
    };
    let original_name = gzip.header().name.clone().map(EntryName::new);
    Ok(GzInfo {
        content,
        original_name,
    })
}

/// Unpacks a single gz file into the new file `dest`.
///
/// The file gets the modification time the gz file stores.
///
/// # Errors
///
/// [`Error::DestinationExists`] where anything is at `dest` already. After any
/// error `dest` does not exist, whether or not completed files are kept, unless
/// it did before or the error is [`Error::LeftBehind`].
pub fn unpack_gz(
    archive: impl Read,
    dest: impl AsRef<Path>,
    options: Options<'_>,
) -> Result<Report, Error> {
    let mut file = SingleFile::create(dest.as_ref(), options.limits)?;
    match copy_single(archive, options.progress, &mut file) {
        Ok(modified) => Ok(file.finish(modified)),
        Err(error) => Err(file.abandon(error)),
    }
}

fn copy_single(
    archive: impl Read,
    progress: Option<Progress<'_>>,
    file: &mut SingleFile,
) -> Result<Option<SystemTime>, Error> {
    let mut gzip = Gzip::new(archive, progress)?;
    copy(&mut gzip, |bytes| file.write(bytes))?;
    Ok(gzip.header().modified)
}

/// Unpacks a tar.gz into the new folder `dest`.
///
/// Modification times are restored, and so are permissions, except that the
/// owner can always read and write, and that setuid, setgid and sticky are
/// left out.
///
/// # Errors
///
/// [`Error::DestinationExists`] where anything is at `dest` already, and
/// [`Error::Damaged`] where the gz file does not hold a tar. After any error
/// `dest` does not exist, unless it did before, completed files are kept
/// ([`Options::keep_completed_files`]) or the error is [`Error::LeftBehind`].
pub fn unpack_tar_gz(
    archive: impl Read,
    dest: impl AsRef<Path>,
    options: Options<'_>,
) -> Result<Report, Error> {
    let mut names = NameReader::new(options.decode_name);
    unpack_into_folder(
        dest.as_ref(),
        options.limits,
        options.keep_completed_files,
        |folder| {
            let mut tar = Tar::new(Gzip::new(archive, options.progress)?);
            unpack_tar_entries(&mut tar, &mut names, folder)?;
            tar.drain()
        },
    )
}

/// Unpacks a tar into the new folder `dest`, as [`unpack_tar_gz`] does.
///
/// A tar has no checksum over its content. Damage there goes unnoticed, and so
/// does a tar that was cut off exactly between two entries.
///
/// # Errors
///
/// Those of [`unpack_tar_gz`].
pub fn unpack_tar(
    archive: impl Read,
    dest: impl AsRef<Path>,
    options: Options<'_>,
) -> Result<Report, Error> {
    let mut names = NameReader::new(options.decode_name);
    unpack_into_folder(
        dest.as_ref(),
        options.limits,
        options.keep_completed_files,
        |folder| {
            let mut tar = Tar::new(Source::new(archive, options.progress));
            unpack_tar_entries(&mut tar, &mut names, folder)
        },
    )
}

/// Unpacks a zip into the new folder `dest`.
///
/// It reads content that is stored, or compressed with DEFLATE or Deflate64,
/// and with a password ([`Options::password`]) also what is encrypted with
/// ZipCrypto or WinZip's AES. `archive` is read from its start, wherever its
/// position is.
///
/// The names, sizes and methods of all entries, and the password, are checked
/// before anything is written. Names that are not UTF-8 go to the app's decoder
/// ([`Options::decode_names`]), and without one are read as code page 437.
/// Some programs for Windows, `Compress-Archive` of Windows PowerShell 5.1
/// among them, write `\` between folders. It is read as `/` where the entry was
/// made on MS-DOS or Windows and its name has no `/`, but not in a name that is
/// read as code page 437, where it can be half of a character.
///
/// Modification times and permissions are restored as [`unpack_tar_gz`] does,
/// where the zip holds them. Some programs, Windows Explorer among them, store
/// only the local time of the computer that made the zip, without its time
/// zone. Such a time goes to the app ([`Options::read_local_times`]), and is
/// otherwise taken for UTC, so it is off by that zone's offset.
///
/// # Errors
///
/// Before anything is written: [`Error::PasswordRequired`],
/// [`Error::WrongPassword`] and [`Error::UnsupportedEntries`] with a list of
/// the entries that cannot be unpacked, unless
/// [`Options::skip_unreadable_entries`] is set, and [`Error::UnsafePath`]. A
/// password that fits none of the encrypted entries is
/// [`Error::WrongPassword`] even then.
///
/// [`Error::WrongPasswordOrDamaged`] where the content of an encrypted entry
/// turns out not to be valid, and [`Error::DestinationExists`] where anything
/// is at `dest` already. After any error `dest` does not exist, unless it did
/// before, completed files are kept ([`Options::keep_completed_files`]) or the
/// error is [`Error::LeftBehind`].
pub fn unpack_zip(
    archive: impl Read + Seek,
    dest: impl AsRef<Path>,
    options: Options<'_>,
) -> Result<Report, Error> {
    let mut names = NameReader::new(options.decode_name);
    let mut zip = Zip::new(archive, options.progress, options.password.as_deref())?;
    let mut check = ZipCheck::new(options.limits, options.skip_unreadable_entries);
    let mut times = LocalTimes::new(options.read_local_time);
    let mut entries = zip.entries(&mut names, &mut times, |entry| check.entry(entry))?;
    zip.uncounted(|zip| {
        let skip = options.skip_unreadable_entries;
        check_password(zip, &mut entries, options.limits, skip)
    })?;
    check.finish()?;
    unpack_into_folder(
        dest.as_ref(),
        options.limits,
        options.keep_completed_files,
        |folder| unpack_zip_entries(&mut zip, &entries, &mut names, folder),
    )
}

struct ZipCheck {
    budget: Budget,
    has_top_folder: bool,
    skip_unreadable_entries: bool,
    encrypted: Vec<EntryName>,
    unsupported: Vec<Skipped>,
}

impl ZipCheck {
    fn new(limits: Limits, skip_unreadable_entries: bool) -> Self {
        Self {
            budget: Budget::new(limits),
            has_top_folder: false,
            skip_unreadable_entries,
            encrypted: Vec::new(),
            unsupported: Vec::new(),
        }
    }

    fn entry(&mut self, entry: &zip::Entry) -> Result<(), Error> {
        let mut local = self.budget.check_and_count(&entry.path)?;
        if entry.kind == zip::Kind::File {
            local = local.of_a_file()?;
        }
        if local.names.is_empty() && std::mem::replace(&mut self.has_top_folder, true) {
            self.budget.take_file()?;
        }
        let Some(reason) = entry.obstacle.filter(|_| !self.skip_unreadable_entries) else {
            return Ok(());
        };
        let name = entry.path.entry_name();
        if reason == SkipReason::PasswordRequired {
            self.encrypted.push(name);
        } else {
            self.unsupported.push(Skipped { name, reason });
        }
        Ok(())
    }

    fn finish(self) -> Result<(), Error> {
        if !self.encrypted.is_empty() {
            return Err(Error::PasswordRequired {
                entries: self.encrypted,
            });
        }
        if !self.unsupported.is_empty() {
            return Err(Error::UnsupportedEntries {
                entries: self.unsupported,
            });
        }
        Ok(())
    }
}

fn check_password<R: Read + Seek>(
    zip: &mut Zip<'_, R>,
    entries: &mut [zip::Entry],
    limits: Limits,
    skip_unreadable_entries: bool,
) -> Result<(), Error> {
    let mut fits_any = false;
    let mut fits_all = true;
    for entry in &mut *entries {
        match zip.password_fits(entry)? {
            None => continue,
            Some(true) => fits_any |= !entry.is_weakly_checked(),
            Some(false) => {
                entry.obstacle = Some(SkipReason::WrongPassword);
                fits_all = false;
            }
        }
        zip.show_progress()?;
    }
    if fits_all {
        return Ok(());
    }
    if skip_unreadable_entries {
        fits_any |= check_content(zip, entries, limits)?;
        if fits_any {
            return Ok(());
        }
    }
    let wrong = (entries.iter())
        .filter(|entry| entry.obstacle == Some(SkipReason::WrongPassword))
        .map(|entry| entry.path.entry_name());
    Err(Error::WrongPassword {
        entries: wrong.collect(),
    })
}

fn check_content<R: Read + Seek>(
    zip: &mut Zip<'_, R>,
    entries: &mut [zip::Entry],
    limits: Limits,
) -> Result<bool, Error> {
    let mut budget = Budget::new(limits);
    let mut fits_any = false;
    for entry in entries {
        if entry.obstacle.is_some() || !entry.is_weakly_checked() {
            continue;
        }
        let mut has_content = false;
        let checked = copy(&mut zip.content(entry)?, |bytes| {
            has_content = true;
            budget.take_bytes(bytes.len() as u64)
        });
        match checked {
            Ok(()) => fits_any |= has_content,
            Err(Error::WrongPasswordOrDamaged { .. }) => {
                entry.obstacle = Some(SkipReason::WrongPassword);
            }
            Err(error) => return Err(error),
        }
        zip.show_progress()?;
    }
    Ok(fits_any)
}

fn unpack_zip_entries<R: Read + Seek>(
    zip: &mut Zip<'_, R>,
    entries: &[zip::Entry],
    names: &mut NameReader<'_>,
    folder: &mut Folder,
) -> Result<(), Error> {
    for entry in entries {
        let zip::Entry {
            path,
            kind,
            mode,
            modified,
            obstacle,
            ..
        } = entry;
        match (obstacle, kind) {
            (Some(reason), _) => folder.skip_entry(path, *reason)?,
            (None, zip::Kind::File) => {
                if folder.begin_file(path, *mode, *modified, None)? {
                    copy(&mut zip.content(entry)?, |bytes| folder.write(bytes))?;
                    folder.end_file()?;
                }
            }
            (None, zip::Kind::Folder) => folder.folder(path, *mode, *modified)?,
            (None, zip::Kind::SymbolicLink) => {
                folder.symbolic_link(path, &zip.link_target(entry, names)?)?;
            }
            (None, zip::Kind::Special) => folder.skip_entry(path, SkipReason::Special)?,
        }
        zip.show_progress()?;
    }
    folder.finish(|| zip.show_progress())
}

fn copy(
    from: &mut impl ByteStream,
    mut write: impl FnMut(&[u8]) -> Result<(), Error>,
) -> Result<(), Error> {
    loop {
        let bytes = from.fill()?;
        if bytes.is_empty() {
            return Ok(());
        }
        write(bytes)?;
        let count = bytes.len();
        from.consume(count);
        from.show_progress()?;
    }
}

fn unpack_into_folder(
    dest: &Path,
    limits: Limits,
    keep_completed_files: bool,
    unpack: impl FnOnce(&mut Folder) -> Result<(), Error>,
) -> Result<Report, Error> {
    let mut folder = Folder::create(dest, limits, keep_completed_files)?;
    match unpack(&mut folder) {
        Ok(()) => Ok(folder.into_report()),
        Err(error) => Err(folder.abandon(error)),
    }
}

fn unpack_tar_entries<S: ByteStream>(
    tar: &mut Tar<S>,
    names: &mut NameReader<'_>,
    folder: &mut Folder,
) -> Result<(), Error> {
    while let Some(Entry {
        path,
        kind,
        mode,
        modified,
    }) = tar.next_entry()?
    {
        let path = names.tar_path(path);
        match kind {
            Kind::File { unknown_type } => {
                if folder.begin_file(&path, mode, modified, unknown_type)? {
                    copy_tar_content(tar, folder)?;
                    folder.end_file()?;
                }
            }
            Kind::Folder => folder.folder(&path, mode, modified)?,
            Kind::SymbolicLink { target } => {
                folder.symbolic_link(&path, &names.tar_name(target))?;
            }
            Kind::HardLink { target } => folder.hard_link(&path, &names.tar_path(target))?,
            Kind::Special => folder.skip_entry(&path, SkipReason::Special)?,
        }
        tar.show_progress()?;
    }
    folder.finish(|| tar.show_progress())
}

fn copy_tar_content<S: ByteStream>(tar: &mut Tar<S>, folder: &mut Folder) -> Result<(), Error> {
    loop {
        match tar.piece()? {
            Piece::Data(bytes) => {
                folder.write(bytes)?;
                let count = bytes.len();
                tar.advance_data(count);
            }
            Piece::Zeros(count) => {
                let count = count.min(ZEROS_AT_ONCE);
                folder.write_zeros(count)?;
                tar.advance_zeros(count);
            }
            Piece::End => return Ok(()),
        }
        tar.show_progress()?;
    }
}
