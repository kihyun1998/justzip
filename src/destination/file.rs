use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::Budget;
#[cfg(unix)]
use super::system::permissions;
use super::system::retry;
use crate::{Error, Limits, Report};

static ZEROS: [u8; 64 * 1024] = [0; 64 * 1024];

pub(super) struct Remains {
    pub(super) path: PathBuf,
    pub(super) source: io::Error,
}

pub(super) fn after_cleaning_up(cause: Error, removed: Result<(), Remains>) -> Error {
    match removed {
        Ok(()) => cause,
        Err(Remains { path, source }) => Error::LeftBehind {
            cause: Box::new(cause),
            path,
            source,
        },
    }
}

pub(super) struct PartialFile {
    file: Option<File>,
    path: PathBuf,
}

impl PartialFile {
    pub(super) fn create(path: PathBuf, mode: Option<u32>) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if let Some(mode) = mode {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(permissions(mode) | 0o600);
        }
        #[cfg(not(unix))]
        let _ = mode;
        Ok(Self {
            file: Some(options.open(&path)?),
            path,
        })
    }

    pub(super) fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let file = self.file.as_mut().expect("the file is open");
        file.write_all(bytes)
    }

    pub(super) fn write_zeros(&mut self, mut count: u64) -> io::Result<()> {
        while count > 0 {
            let now = count.min(ZEROS.len() as u64);
            self.write(&ZEROS[..now as usize])?;
            count -= now;
        }
        Ok(())
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn finish(mut self, modified: Option<SystemTime>) {
        if let (Some(file), Some(modified)) = (self.file.take(), modified) {
            let _ = file.set_modified(modified);
        }
    }

    pub(super) fn remove(mut self) -> Result<(), Remains> {
        self.file = None;
        retry(|| fs::remove_file(&self.path)).map_err(|source| Remains {
            path: self.path.clone(),
            source,
        })
    }
}

impl Drop for PartialFile {
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = retry(|| fs::remove_file(&self.path));
        }
    }
}

pub(crate) struct SingleFile {
    partial: PartialFile,
    budget: Budget,
}

impl SingleFile {
    pub(crate) fn create(dest: &Path, limits: Limits) -> Result<Self, Error> {
        let mut budget = Budget::new(limits);
        let partial = PartialFile::create(dest.to_path_buf(), None)
            .map_err(|error| creation_error(dest, error))?;
        budget.take_file()?;
        Ok(Self { partial, budget })
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.budget.take_bytes(bytes.len() as u64)?;
        Ok(self.partial.write(bytes)?)
    }

    pub(crate) fn finish(self, modified: Option<SystemTime>) -> Report {
        self.partial.finish(modified);
        Report::default()
    }

    pub(crate) fn abandon(self, cause: Error) -> Error {
        after_cleaning_up(cause, self.partial.remove())
    }
}

pub(super) fn creation_error(dest: &Path, error: io::Error) -> Error {
    if fs::symlink_metadata(dest).is_ok() {
        Error::DestinationExists {
            path: dest.to_path_buf(),
        }
    } else {
        Error::Io(error)
    }
}
