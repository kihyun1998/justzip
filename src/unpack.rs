use std::io::Read;
use std::path::Path;
use std::time::SystemTime;

use crate::destination::{Folder, SingleFile};
use crate::gzip::Gzip;
use crate::options::Progress;
use crate::stream::{ByteStream, Source};
use crate::tar::{self, Entry, Kind, Piece, Tar};
use crate::{EntryName, Error, Options, Report};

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
    loop {
        let bytes = gzip.fill()?;
        if bytes.is_empty() {
            return Ok(gzip.header().modified);
        }
        file.write(bytes)?;
        let count = bytes.len();
        gzip.consume(count);
        gzip.report()?;
    }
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
    unpack_into_folder(dest.as_ref(), options, |progress, folder| {
        let mut tar = Tar::new(Gzip::new(archive, progress)?);
        unpack_entries(&mut tar, folder)?;
        tar.drain()
    })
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
    unpack_into_folder(dest.as_ref(), options, |progress, folder| {
        unpack_entries(&mut Tar::new(Source::new(archive, progress)), folder)
    })
}

fn unpack_into_folder<'a>(
    dest: &Path,
    options: Options<'a>,
    unpack: impl FnOnce(Option<Progress<'a>>, &mut Folder) -> Result<(), Error>,
) -> Result<Report, Error> {
    let mut folder = Folder::create(dest, options.limits, options.keep_completed_files)?;
    match unpack(options.progress, &mut folder) {
        Ok(()) => Ok(folder.into_report()),
        Err(error) => Err(folder.abandon(error)),
    }
}

fn unpack_entries<S: ByteStream>(tar: &mut Tar<S>, folder: &mut Folder) -> Result<(), Error> {
    while let Some(Entry {
        path,
        kind,
        mode,
        modified,
    }) = tar.next_entry()?
    {
        match kind {
            Kind::File => {
                if folder.begin_file(&path, mode, modified)? {
                    copy_content(tar, folder)?;
                    folder.end_file()?;
                }
            }
            Kind::Folder => folder.folder(&path, mode, modified)?,
            Kind::SymbolicLink { target } => folder.symbolic_link(&path, &target)?,
            Kind::HardLink { target } => folder.hard_link(&path, &target)?,
            Kind::Special => folder.special(&path)?,
        }
        tar.report()?;
    }
    folder.finish(|| tar.report())
}

fn copy_content<S: ByteStream>(tar: &mut Tar<S>, folder: &mut Folder) -> Result<(), Error> {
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
        tar.report()?;
    }
}
