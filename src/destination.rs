mod file;
mod system;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub(crate) use file::SingleFile;
use file::{PartialFile, Remains, after_cleaning_up, creation_error};
use system::{
    lead_to_folder, make_folder, make_link, remove_leaf, remove_tree, retry, set_folder_time,
};

use crate::name::{self, ArchivePath, LocalPath, MAX_PATH, Step};
use crate::{Converted, EntryName, Error, Limit, Limits, Renamed, Report, SkipReason, Skipped};

/// The most links followed on the way to one file, as many as Linux follows.
const MAX_LINKS: u32 = 40;

pub(crate) struct Budget {
    bytes: u64,
    files: u64,
}

impl Budget {
    pub(crate) fn new(limits: Limits) -> Self {
        Self {
            bytes: limits.max_bytes,
            files: limits.max_files,
        }
    }

    pub(crate) fn take_bytes(&mut self, count: u64) -> Result<(), Error> {
        self.bytes = self.bytes.checked_sub(count).ok_or(Error::LimitReached {
            limit: Limit::Bytes,
        })?;
        Ok(())
    }

    pub(crate) fn take_file(&mut self) -> Result<(), Error> {
        self.files = self.files.checked_sub(1).ok_or(Error::LimitReached {
            limit: Limit::Files,
        })?;
        Ok(())
    }

    pub(crate) fn check_and_count(&mut self, path: &ArchivePath) -> Result<LocalPath, Error> {
        let local = name::local_path(path)?;
        if !local.names.is_empty() {
            self.take_file()?;
        }
        Ok(local)
    }
}

pub(crate) struct Folder {
    root: PathBuf,
    keep_completed_files: bool,
    budget: Budget,
    report: Report,
    current: Option<CurrentFile>,
    completed: bool,
    made: HashMap<PathBuf, ArchivePath>,
    renamed: BTreeMap<PathBuf, Renamed>,
    converted: BTreeMap<PathBuf, Converted>,
    links: BTreeMap<PathBuf, Link>,
    refused_links: HashSet<PathBuf>,
    crowded_out: HashSet<ArchivePath>,
    folder_times: HashMap<PathBuf, SystemTime>,
    last_parent: Option<(Vec<OsString>, PathBuf)>,
    closed: bool,
}

struct CurrentFile {
    partial: PartialFile,
    place: Place,
    modified: Option<SystemTime>,
    unknown_type: Option<u8>,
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
            converted: BTreeMap::new(),
            links: BTreeMap::new(),
            refused_links: HashSet::new(),
            crowded_out: HashSet::new(),
            folder_times: HashMap::new(),
            last_parent: None,
            closed: false,
        })
    }

    pub(crate) fn begin_file(
        &mut self,
        path: &ArchivePath,
        mode: Option<u32>,
        modified: Option<SystemTime>,
        unknown_type: Option<u8>,
    ) -> Result<bool, Error> {
        let local = self.budget.check_and_count(path)?.of_a_file()?;
        let place = self.place(path, local);
        let Some(place) = self.unless_skipped(path, place)? else {
            return Ok(false);
        };
        let partial = PartialFile::create(self.writing_path(&place)?, mode)?;
        self.current = Some(CurrentFile {
            partial,
            place,
            modified,
            unknown_type,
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
            unknown_type,
        } = self.current.take().expect("a file was started");
        let written = partial.path().to_path_buf();
        partial.finish(modified);
        let converted = unknown_type.map(|type_flag| Converted {
            name: place.name.clone(),
            type_flag,
        });
        let path = place.path.clone();
        self.settle(&written, place)?;
        self.converted
            .extend(converted.map(|converted| (path, converted)));
        Ok(())
    }

    pub(crate) fn folder(
        &mut self,
        path: &ArchivePath,
        mode: Option<u32>,
        modified: Option<SystemTime>,
    ) -> Result<(), Error> {
        let local = self.budget.check_and_count(path)?;
        let folder = self.find_or_make_folder(path, local, mode);
        if let (Some(folder), Some(modified)) = (self.unless_skipped(path, folder)?, modified) {
            self.folder_times.insert(folder, modified);
        }
        Ok(())
    }

    fn find_or_make_folder(
        &mut self,
        path: &ArchivePath,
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
            system::narrow_permissions(&self.root.join(&folder), mode)?;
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

    pub(crate) fn symbolic_link(&mut self, path: &ArchivePath, target: &[u8]) -> Result<(), Error> {
        let local = self.budget.check_and_count(path)?;
        let made = self
            .place(path, local)
            .and_then(|place| self.make_symbolic_link(place, target));
        self.unless_skipped(path, made).map(|_| ())
    }

    pub(crate) fn hard_link(
        &mut self,
        path: &ArchivePath,
        target: &ArchivePath,
    ) -> Result<(), Error> {
        let local = self.budget.check_and_count(path)?;
        let made = self
            .place(path, local)
            .and_then(|place| self.make_hard_link(place, target));
        self.unless_skipped(path, made).map(|_| ())
    }

    fn target_steps(&mut self, place: &Place, target: &[u8]) -> Result<Vec<Step>, Refusal> {
        if target.is_empty() || target.len() > MAX_PATH {
            return Err(Refusal::Skip(SkipReason::LinkRefused));
        }
        name::target_steps(target).ok_or_else(|| self.refuse_leading_outside(place))
    }

    fn make_symbolic_link(&mut self, place: Place, target: &[u8]) -> Result<(), Refusal> {
        let steps = self.target_steps(&place, target)?;
        self.resolve(&parent_of(&place.path), steps.clone(), Walk::LinkTarget)
            .map_err(refused_by_system)?
            .ok_or_else(|| self.refuse_leading_outside(&place))?;
        let written = self.writing_path(&place)?;
        make_link(&name::link_text(target, &steps), &written, false).map_err(refused_by_system)?;
        let link = Link {
            name: place.name.clone(),
            target: target.to_vec(),
        };
        let path = place.path.clone();
        self.settle(&written, place)?;
        self.links.insert(path, link);
        Ok(())
    }

    fn make_hard_link(&mut self, place: Place, target: &ArchivePath) -> Result<(), Refusal> {
        let steps = self.target_steps(&place, &target.text)?;
        let found = self
            .resolve(Path::new(""), steps, Walk::HardLinkTarget)
            .map_err(refused_by_system)?
            .ok_or_else(|| self.refuse_leading_outside(&place))?;
        if (target.normalized()).is_some_and(|target| self.crowded_out.contains(&target)) {
            return Err(Refusal::Skip(SkipReason::LinkTargetMissing));
        }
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
        let written = self.writing_path(&place)?;
        fs::hard_link(self.root.join(found), &written).map_err(refused_by_system)?;
        Ok(self.settle(&written, place)?)
    }

    pub(crate) fn skip_entry(
        &mut self,
        path: &ArchivePath,
        reason: SkipReason,
    ) -> Result<(), Error> {
        self.budget.check_and_count(path)?;
        self.skip(path.entry_name(), reason);
        Ok(())
    }

    pub(crate) fn finish(
        &mut self,
        mut show_progress: impl FnMut() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut outside = Vec::new();
        for path in self.links.keys() {
            show_progress()?;
            match self.follow(path)? {
                None => outside.push(path.clone()),
                Some(target) => {
                    if cfg!(windows) && self.metadata(&target)?.is_some_and(|found| found.is_dir())
                    {
                        lead_to_folder(&self.root.join(path))?;
                    }
                }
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
        self.report.converted = std::mem::take(&mut self.converted).into_values().collect();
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

    fn unless_skipped<T>(
        &mut self,
        path: &ArchivePath,
        outcome: Result<T, Refusal>,
    ) -> Result<Option<T>, Error> {
        match outcome {
            Ok(value) => Ok(Some(value)),
            Err(Refusal::Skip(reason)) => {
                self.skip(path.entry_name(), reason);
                Ok(None)
            }
            Err(Refusal::Fail(error)) => Err(error),
        }
    }

    fn place(&mut self, path: &ArchivePath, local: LocalPath) -> Result<Place, Refusal> {
        let (at, found) = self.locate(path, &local)?;
        self.claim(path, local, at, found)
    }

    fn locate(
        &mut self,
        path: &ArchivePath,
        local: &LocalPath,
    ) -> Result<(PathBuf, Option<Metadata>), Refusal> {
        let (last, parent) = local.names.split_last().ok_or(NAME_TAKEN)?;
        let at = self.parent(path, parent)?.ok_or(NAME_TAKEN)?.join(last);
        let found = self.metadata(&at)?;
        Ok((at, found))
    }

    fn claim(
        &mut self,
        name: &ArchivePath,
        local: LocalPath,
        path: PathBuf,
        found: Option<Metadata>,
    ) -> Result<Place, Refusal> {
        if let Some(found) = &found {
            let is_same = self.made.get(&path) == Some(&local.path);
            if !is_same {
                self.crowded_out.insert(local.path);
                return Err(NAME_TAKEN);
            }
            if found.is_dir() && !self.is_empty(&path)? {
                return Err(NAME_TAKEN);
            }
        }
        Ok(Place {
            name: name.entry_name(),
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
            return Ok(self.root.join(&place.path));
        }
        let parent = parent_of(&place.path);
        for number in 0u64.. {
            let spare = parent.join(format!(".justzip-{number}"));
            if self.metadata(&spare)?.is_none() {
                return Ok(self.root.join(spare));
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
        self.made.insert(path, local.path);
    }

    fn remove_made(&mut self, path: &Path) -> Result<(), Error> {
        retry(|| remove_leaf(&self.root.join(path)))?;
        self.made.remove(path);
        self.links.remove(path);
        self.renamed.remove(path);
        self.converted.remove(path);
        self.folder_times.remove(path);
        Ok(())
    }

    fn skip(&mut self, name: EntryName, reason: SkipReason) {
        self.report.skipped.push(Skipped { name, reason });
    }

    fn refuse_leading_outside(&mut self, place: &Place) -> Refusal {
        self.refused_links.insert(place.path.clone());
        Refusal::Skip(SkipReason::LinkOutside)
    }

    fn parent(&mut self, path: &ArchivePath, names: &[OsString]) -> Result<Option<PathBuf>, Error> {
        if let Some((last, path)) = &self.last_parent {
            if last == names {
                return Ok(Some(path.clone()));
            }
        }
        let steps = names.iter().cloned().map(Step::Into).collect();
        let parent = self
            .resolve(Path::new(""), steps, Walk::Entry)?
            .ok_or_else(|| Error::UnsafePath {
                name: path.entry_name(),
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
        system::metadata(&self.root.join(path))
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

fn refused_by_system(_: io::Error) -> Refusal {
    Refusal::Skip(SkipReason::LinkRefused)
}
