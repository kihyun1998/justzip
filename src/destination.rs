use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::name::{self, LocalPath, MAX_PATH, Step};
use crate::{EntryName, Error, Limit, Limits, Renamed, Report, SkipReason, Skipped};

/// The most links followed on the way to one file, as many as Linux follows.
const MAX_LINKS: u32 = 40;

static ZEROS: [u8; 64 * 1024] = [0; 64 * 1024];

struct Budget {
    bytes: u64,
    files: u64,
}

impl Budget {
    fn new(limits: Limits) -> Self {
        Self {
            bytes: limits.max_bytes,
            files: limits.max_files,
        }
    }

    fn take_bytes(&mut self, count: u64) -> Result<(), Error> {
        self.bytes = self.bytes.checked_sub(count).ok_or(Error::LimitReached {
            limit: Limit::Bytes,
        })?;
        Ok(())
    }

    fn take_file(&mut self) -> Result<(), Error> {
        self.files = self.files.checked_sub(1).ok_or(Error::LimitReached {
            limit: Limit::Files,
        })?;
        Ok(())
    }
}

struct Remains {
    path: PathBuf,
    source: io::Error,
}

fn after_cleaning_up(cause: Error, removed: Result<(), Remains>) -> Error {
    match removed {
        Ok(()) => cause,
        Err(Remains { path, source }) => Error::LeftBehind {
            cause: Box::new(cause),
            path,
            source,
        },
    }
}

struct PartialFile {
    file: Option<File>,
    path: PathBuf,
}

impl PartialFile {
    fn create(path: PathBuf, mode: Option<u32>) -> io::Result<Self> {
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

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file
            .as_mut()
            .map_or(Ok(()), |file| file.write_all(bytes))
    }

    fn write_zeros(&mut self, mut count: u64) -> io::Result<()> {
        while count > 0 {
            let now = count.min(ZEROS.len() as u64);
            self.write(&ZEROS[..now as usize])?;
            count -= now;
        }
        Ok(())
    }

    fn finish(mut self, modified: Option<SystemTime>) {
        if let (Some(file), Some(modified)) = (self.file.take(), modified) {
            let _ = file.set_modified(modified);
        }
    }

    fn remove(mut self) -> Result<(), Remains> {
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

fn creation_error(dest: &Path, error: io::Error) -> Error {
    if fs::symlink_metadata(dest).is_ok() {
        Error::DestinationExists {
            path: dest.to_path_buf(),
        }
    } else {
        Error::Io(error)
    }
}

pub(crate) struct Folder {
    root: PathBuf,
    keep_completed_files: bool,
    budget: Budget,
    report: Report,
    current: Option<CurrentFile>,
    completed: bool,
    made: HashMap<PathBuf, Vec<u8>>,
    renamed: BTreeMap<PathBuf, Renamed>,
    links: BTreeMap<PathBuf, Link>,
    refused_links: HashSet<PathBuf>,
    folder_times: HashMap<PathBuf, SystemTime>,
    last_parent: Option<(Vec<OsString>, PathBuf)>,
    closed: bool,
}

struct CurrentFile {
    partial: PartialFile,
    place: Place,
    modified: Option<SystemTime>,
}

struct Link {
    name: EntryName,
    target: Vec<u8>,
}

struct Place {
    name: EntryName,
    local: LocalPath,
    path: PathBuf,
    is_taken: bool,
}

enum Refusal {
    Skip(SkipReason),
    Fail(Error),
}

const NAME_TAKEN: Refusal = Refusal::Skip(SkipReason::NameTaken);

impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        Self::Fail(error)
    }
}

impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Self {
        Self::Fail(error.into())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Walk {
    Entry,
    LinkTarget,
    HardLinkTarget,
}

impl Folder {
    pub(crate) fn create(
        dest: &Path,
        limits: Limits,
        keep_completed_files: bool,
    ) -> Result<Self, Error> {
        let root = std::path::absolute(dest)?;
        fs::create_dir(&root).map_err(|error| creation_error(dest, error))?;
        Ok(Self {
            root,
            keep_completed_files,
            budget: Budget::new(limits),
            report: Report::default(),
            current: None,
            completed: false,
            made: HashMap::new(),
            renamed: BTreeMap::new(),
            links: BTreeMap::new(),
            refused_links: HashSet::new(),
            folder_times: HashMap::new(),
            last_parent: None,
            closed: false,
        })
    }

    pub(crate) fn begin_file(
        &mut self,
        path: &[u8],
        mode: Option<u32>,
        modified: Option<SystemTime>,
    ) -> Result<bool, Error> {
        let local = self.check(path)?;
        if local.names.is_empty() {
            return Err(Error::damaged("a file has no name"));
        }
        let place = self.place(path, local);
        let Some(place) = self.unless_skipped(path, place)? else {
            return Ok(false);
        };
        let partial = PartialFile::create(self.root.join(self.writing_path(&place)?), mode)?;
        self.current = Some(CurrentFile {
            partial,
            place,
            modified,
        });
        Ok(true)
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.budget.take_bytes(bytes.len() as u64)?;
        self.with_current(|partial| partial.write(bytes))
    }

    pub(crate) fn write_zeros(&mut self, count: u64) -> Result<(), Error> {
        self.budget.take_bytes(count)?;
        self.with_current(|partial| partial.write_zeros(count))
    }

    fn with_current(
        &mut self,
        write: impl FnOnce(&mut PartialFile) -> io::Result<()>,
    ) -> Result<(), Error> {
        let current = self.current.as_mut().expect("a file was started");
        Ok(write(&mut current.partial)?)
    }

    pub(crate) fn end_file(&mut self) -> Result<(), Error> {
        let CurrentFile {
            partial,
            place,
            modified,
        } = self.current.take().expect("a file was started");
        let written = partial.path.clone();
        partial.finish(modified);
        self.settle(&written, place)
    }

    pub(crate) fn folder(
        &mut self,
        path: &[u8],
        mode: Option<u32>,
        modified: Option<SystemTime>,
    ) -> Result<(), Error> {
        let local = self.check(path)?;
        let folder = self.find_or_make_folder(path, local, mode);
        if let (Some(folder), Some(modified)) = (self.unless_skipped(path, folder)?, modified) {
            self.folder_times.insert(folder, modified);
        }
        Ok(())
    }

    fn find_or_make_folder(
        &mut self,
        path: &[u8],
        local: LocalPath,
        mode: Option<u32>,
    ) -> Result<PathBuf, Refusal> {
        let (folder, found) = if local.names.is_empty() {
            (PathBuf::new(), self.metadata(Path::new(""))?)
        } else {
            self.locate(path, &local)?
        };
        if found.as_ref().is_some_and(Metadata::is_dir) {
            #[cfg(unix)]
            self.narrow_permissions(&folder, mode)?;
            return Ok(folder);
        }
        let place = self.claim(path, local, folder, found)?;
        if place.is_taken {
            self.remove_made(&place.path)?;
        }
        make_folder(&self.root.join(&place.path), mode)?;
        let folder = place.path.clone();
        self.record(place);
        Ok(folder)
    }

    pub(crate) fn symbolic_link(&mut self, path: &[u8], target: &[u8]) -> Result<(), Error> {
        let local = self.check(path)?;
        let made = self
            .place(path, local)
            .and_then(|place| self.make_symbolic_link(place, target));
        self.unless_skipped(path, made).map(|_| ())
    }

    pub(crate) fn hard_link(&mut self, path: &[u8], target: &[u8]) -> Result<(), Error> {
        let local = self.check(path)?;
        let made = self
            .place(path, local)
            .and_then(|place| self.make_hard_link(place, target));
        self.unless_skipped(path, made).map(|_| ())
    }

    fn target_steps(&mut self, place: &Place, target: &[u8]) -> Result<Vec<Step>, Refusal> {
        if target.is_empty() || target.len() > MAX_PATH {
            return Err(Refusal::Skip(SkipReason::LinkRefused));
        }
        name::target_steps(target).ok_or_else(|| self.refuse_link(place))
    }

    fn make_symbolic_link(&mut self, place: Place, target: &[u8]) -> Result<(), Refusal> {
        let steps = self.target_steps(&place, target)?;
        self.resolve(&parent_of(&place.path), steps.clone(), Walk::LinkTarget)
            .map_err(link_refused)?
            .ok_or_else(|| self.refuse_link(&place))?;
        let written = self.root.join(self.writing_path(&place)?);
        make_link(&name::link_text(target, &steps), &written, false).map_err(link_refused)?;
        let link = Link {
            name: place.name.clone(),
            target: target.to_vec(),
        };
        let path = place.path.clone();
        self.settle(&written, place)?;
        self.links.insert(path, link);
        Ok(())
    }

    fn make_hard_link(&mut self, place: Place, target: &[u8]) -> Result<(), Refusal> {
        let steps = self.target_steps(&place, target)?;
        let found = self
            .resolve(Path::new(""), steps, Walk::HardLinkTarget)
            .map_err(link_refused)?
            .ok_or_else(|| self.refuse_link(&place))?;
        if let Some(link) = self.links.get(&found) {
            let target = link.target.clone();
            return self.make_symbolic_link(place, &target);
        }
        let to = self.metadata(&found)?;
        if !to
            .ok_or(Refusal::Skip(SkipReason::LinkTargetMissing))?
            .is_file()
        {
            return Err(Refusal::Skip(SkipReason::LinkRefused));
        }
        let written = self.root.join(self.writing_path(&place)?);
        fs::hard_link(self.root.join(found), &written).map_err(link_refused)?;
        Ok(self.settle(&written, place)?)
    }

    pub(crate) fn special(&mut self, path: &[u8]) -> Result<(), Error> {
        self.check(path)?;
        self.skip(EntryName::new(path), SkipReason::Special);
        Ok(())
    }

    pub(crate) fn finish(
        &mut self,
        mut report: impl FnMut() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut outside = Vec::new();
        for path in self.links.keys() {
            report()?;
            match self.follow(path)? {
                None => outside.push(path.clone()),
                #[cfg(windows)]
                Some(target) => self.lead_to_folder(path, &target)?,
                #[cfg(not(windows))]
                Some(_) => {}
            }
        }
        for path in outside {
            if let Some(link) = self.links.remove(&path) {
                self.remove_made(&path)?;
                self.skip(link.name, SkipReason::LinkOutside);
            }
        }
        for (path, modified) in &self.folder_times {
            set_folder_time(&self.root.join(path), *modified);
        }
        Ok(())
    }

    pub(crate) fn into_report(mut self) -> Report {
        self.closed = true;
        self.report.renamed = std::mem::take(&mut self.renamed).into_values().collect();
        std::mem::take(&mut self.report)
    }

    pub(crate) fn abandon(mut self, cause: Error) -> Error {
        after_cleaning_up(cause, self.clean_up())
    }

    fn clean_up(&mut self) -> Result<(), Remains> {
        self.closed = true;
        let removed = match self.current.take() {
            Some(current) => current.partial.remove(),
            None => Ok(()),
        };
        if self.keep_completed_files && self.completed && self.finish(|| Ok(())).is_ok() {
            return removed;
        }
        remove_tree(&self.root).map_err(|source| Remains {
            path: self.root.clone(),
            source,
        })
    }

    fn check(&mut self, path: &[u8]) -> Result<LocalPath, Error> {
        if path.len() > MAX_PATH {
            return Err(Error::unsupported("a path over 4096 bytes"));
        }
        let local = name::local_path(path).ok_or_else(|| Error::UnsafePath {
            name: EntryName::new(path),
        })?;
        if !local.names.is_empty() {
            self.budget.take_file()?;
        }
        Ok(local)
    }

    fn unless_skipped<T>(
        &mut self,
        path: &[u8],
        outcome: Result<T, Refusal>,
    ) -> Result<Option<T>, Error> {
        match outcome {
            Ok(value) => Ok(Some(value)),
            Err(Refusal::Skip(reason)) => {
                self.skip(EntryName::new(path), reason);
                Ok(None)
            }
            Err(Refusal::Fail(error)) => Err(error),
        }
    }

    fn place(&mut self, path: &[u8], local: LocalPath) -> Result<Place, Refusal> {
        let (at, found) = self.locate(path, &local)?;
        self.claim(path, local, at, found)
    }

    fn locate(
        &mut self,
        path: &[u8],
        local: &LocalPath,
    ) -> Result<(PathBuf, Option<Metadata>), Refusal> {
        let (last, parent) = local.names.split_last().ok_or(NAME_TAKEN)?;
        let at = self.parent(path, parent)?.ok_or(NAME_TAKEN)?.join(last);
        let found = self.metadata(&at)?;
        Ok((at, found))
    }

    fn claim(
        &self,
        name: &[u8],
        local: LocalPath,
        path: PathBuf,
        found: Option<Metadata>,
    ) -> Result<Place, Refusal> {
        if let Some(found) = &found {
            let is_same = self.made.get(&path) == Some(&local.stored);
            if !is_same || (found.is_dir() && !self.is_empty(&path)?) {
                return Err(NAME_TAKEN);
            }
        }
        Ok(Place {
            name: EntryName::new(name),
            local,
            path,
            is_taken: found.is_some(),
        })
    }

    fn is_empty(&self, folder: &Path) -> io::Result<bool> {
        Ok(fs::read_dir(self.root.join(folder))?.next().is_none())
    }

    fn writing_path(&self, place: &Place) -> Result<PathBuf, Error> {
        if !place.is_taken {
            return Ok(place.path.clone());
        }
        let parent = parent_of(&place.path);
        for number in 0u64.. {
            let spare = parent.join(format!(".justzip-{number}"));
            if self.metadata(&spare)?.is_none() {
                return Ok(spare);
            }
        }
        unreachable!("a folder holds fewer files than there are numbers")
    }

    fn settle(&mut self, written: &Path, place: Place) -> Result<(), Error> {
        if place.is_taken {
            let settled = self
                .remove_made(&place.path)
                .and_then(|()| Ok(retry(|| fs::rename(written, self.root.join(&place.path)))?));
            if settled.is_err() {
                remove_leaf(written)?;
            }
            settled?;
        }
        self.completed = true;
        self.record(place);
        Ok(())
    }

    fn record(&mut self, place: Place) {
        let Place {
            name, local, path, ..
        } = place;
        if let Some(reason) = local.renamed {
            let renamed = Renamed {
                name,
                path: path.clone(),
                reason,
            };
            self.renamed.insert(path.clone(), renamed);
        }
        self.made.insert(path, local.stored);
    }

    fn remove_made(&mut self, path: &Path) -> Result<(), Error> {
        retry(|| remove_leaf(&self.root.join(path)))?;
        self.made.remove(path);
        self.links.remove(path);
        self.renamed.remove(path);
        self.folder_times.remove(path);
        Ok(())
    }

    fn skip(&mut self, name: EntryName, reason: SkipReason) {
        self.report.skipped.push(Skipped { name, reason });
    }

    fn refuse_link(&mut self, place: &Place) -> Refusal {
        self.refused_links.insert(place.path.clone());
        Refusal::Skip(SkipReason::LinkOutside)
    }

    fn parent(&mut self, path: &[u8], names: &[OsString]) -> Result<Option<PathBuf>, Error> {
        if let Some((last, path)) = &self.last_parent {
            if last == names {
                return Ok(Some(path.clone()));
            }
        }
        let steps = names.iter().cloned().map(Step::Into).collect();
        let parent = self
            .resolve(Path::new(""), steps, Walk::Entry)?
            .ok_or_else(|| Error::UnsafePath {
                name: EntryName::new(path),
            })?;
        if !self.metadata(&parent)?.is_some_and(|found| found.is_dir()) {
            let mut folder = PathBuf::new();
            for name in &parent {
                folder.push(name);
                match self.metadata(&folder)? {
                    Some(found) if found.is_dir() => {}
                    Some(_) => return Ok(None),
                    None => {
                        self.budget.take_file()?;
                        make_folder(&self.root.join(&folder), None)?;
                    }
                }
            }
        }
        self.last_parent = Some((names.to_vec(), parent.clone()));
        Ok(Some(parent))
    }

    fn resolve(&self, start: &Path, steps: Vec<Step>, walk: Walk) -> io::Result<Option<PathBuf>> {
        let mut at = start.to_path_buf();
        let ups = steps.iter().map(|step| *step == Step::Up);
        if cfg!(windows) && name::rises_above(at.components().count(), ups) {
            return Ok(None);
        }
        let mut ahead = steps;
        ahead.reverse();
        let mut links = 0;
        while let Some(step) = ahead.pop() {
            let Step::Into(name) = step else {
                if !at.pop() {
                    return Ok(None);
                }
                continue;
            };
            at.push(name);
            if ahead.is_empty() && walk == Walk::HardLinkTarget {
                break;
            }
            match self.metadata(&at)? {
                None if walk != Walk::Entry && self.refused_links.contains(&at) => return Ok(None),
                Some(found) if found.is_symlink() => {
                    links += 1;
                    let target = name::steps_of(&fs::read_link(self.root.join(&at))?);
                    at.pop();
                    let Some(mut target) = target.filter(|_| links <= MAX_LINKS) else {
                        return Ok(None);
                    };
                    target.reverse();

                    ahead.append(&mut target);
                }
                _ => {}
            }
        }
        Ok(Some(at))
    }

    fn follow(&self, link: &Path) -> io::Result<Option<PathBuf>> {
        match name::steps_of(&fs::read_link(self.root.join(link))?) {
            Some(steps) => self.resolve(&parent_of(link), steps, Walk::LinkTarget),
            None => Ok(None),
        }
    }

    fn metadata(&self, path: &Path) -> io::Result<Option<Metadata>> {
        match fs::symlink_metadata(self.root.join(path)) {
            Ok(metadata) => Ok(Some(metadata)),
            Err(error) => match error.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Ok(None),
                _ => Err(error),
            },
        }
    }

    #[cfg(unix)]
    fn narrow_permissions(&self, path: &Path, mode: Option<u32>) -> Result<(), Error> {
        use std::os::unix::fs::PermissionsExt;
        if let (Some(mode), Some(found)) = (mode, self.metadata(path)?) {
            let narrowed = found.permissions().mode() & (permissions(mode) | 0o700);
            fs::set_permissions(self.root.join(path), fs::Permissions::from_mode(narrowed))?;
        }
        Ok(())
    }

    /// Makes a link anew where it leads to a folder. Windows tells links to files
    /// and links to folders apart, and every link is made for a file at first,
    /// as what it leads to may come later.
    #[cfg(windows)]
    fn lead_to_folder(&self, link: &Path, target: &Path) -> io::Result<()> {
        let Some(target) = self.metadata(target)? else {
            return Ok(());
        };
        let link = self.root.join(link);
        if target.is_dir() {
            let text = fs::read_link(&link)?;
            remove_leaf(&link)?;
            make_link(&text, &link, true)?;
        }
        Ok(())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if !self.closed {
            let _ = self.clean_up();
        }
    }
}

fn parent_of(path: &Path) -> PathBuf {
    path.parent().map(Path::to_path_buf).unwrap_or_default()
}

fn link_refused(_: io::Error) -> Refusal {
    Refusal::Skip(SkipReason::LinkRefused)
}

#[cfg(unix)]
fn permissions(mode: u32) -> u32 {
    mode & 0o777
}

fn make_folder(path: &Path, mode: Option<u32>) -> io::Result<()> {
    #[allow(unused_mut)]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(permissions(mode) | 0o700);
    }
    #[cfg(not(unix))]
    let _ = mode;
    builder.create(path)
}

#[cfg(unix)]
fn make_link(target: &Path, link: &Path, _to_folder: bool) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn make_link(target: &Path, link: &Path, to_folder: bool) -> io::Result<()> {
    if to_folder {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    }
}

fn set_folder_time(path: &Path, modified: SystemTime) {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        options
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    }
    let _ = options
        .open(path)
        .and_then(|folder| folder.set_modified(modified));
}

fn remove_leaf(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        return fs::remove_dir(path);
    }
    fs::remove_file(path).or_else(|error| fs::remove_dir(path).map_err(|_| error))
}

/// Removes a folder and all in it. The standard library holds every folder on
/// the way down open, so what is nested too deep for that is removed here.
fn remove_tree(root: &Path) -> io::Result<()> {
    if fs::remove_dir_all(root).is_ok() {
        return Ok(());
    }
    let mut folders = vec![root.to_path_buf()];
    let mut next = 0;
    while let Some(folder) = folders.get(next).cloned() {
        next += 1;
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            } else {
                retry(|| remove_leaf(&entry.path()))?;
            }
        }
    }
    let mut folders = folders.iter().rev();
    folders.try_for_each(|folder| retry(|| fs::remove_dir(folder)))
}

/// Tries a removal or a rename again for a while on Windows, where it fails as
/// long as another program, such as a virus scanner, has the file open.
fn retry<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_DIR_NOT_EMPTY: i32 = 145;
    let mut left = if cfg!(windows) { 10 } else { 0 };
    loop {
        match action().map_err(|error| (error.raw_os_error(), error)) {
            Err((Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_DIR_NOT_EMPTY), _))
                if left > 0 =>
            {
                left -= 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            result => return result.map_err(|(_, error)| error),
        }
    }
}
