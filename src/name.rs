use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use crate::{EntryName, Error, RenameReason};

/// The longest path Linux takes (`PATH_MAX` in `linux/limits.h`).
pub(crate) const MAX_PATH: usize = 4096;

#[derive(Debug, PartialEq, Eq, Hash)]
pub(crate) struct ArchivePath {
    pub(crate) text: Vec<u8>,
    stored: Option<Box<[u8]>>,
}

#[derive(Debug)]
pub(crate) struct LocalPath {
    pub(crate) names: Vec<OsString>,
    pub(crate) path: ArchivePath,
    pub(crate) renamed: Option<RenameReason>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    Up,
    Into(OsString),
}

impl ArchivePath {
    pub(crate) fn new(text: Vec<u8>, stored: Vec<u8>) -> Self {
        let stored = (stored != text).then(|| stored.into_boxed_slice());
        Self { text, stored }
    }

    pub(crate) fn normalized(&self) -> Option<Self> {
        Some(self.joined(&parts_inside(&self.text)?))
    }

    fn joined(&self, text_parts: &[&[u8]]) -> Self {
        let text = text_parts.join(&b'/');
        let Some(stored) = &self.stored else {
            return Self { text, stored: None };
        };
        let parts = parts_inside(stored);
        let stored = parts.map_or_else(|| stored.to_vec(), |parts| parts.join(&b'/'));
        Self::new(text, stored)
    }

    pub(crate) fn entry_name(&self) -> EntryName {
        EntryName::new(&*self.text)
    }
}

impl LocalPath {
    pub(crate) fn of_a_file(self) -> Result<Self, Error> {
        if self.names.is_empty() {
            return Err(Error::damaged("a file has no name"));
        }
        Ok(self)
    }
}

pub(crate) fn check_length(path: &[u8]) -> Result<(), Error> {
    if path.len() > MAX_PATH {
        return Err(Error::unsupported("a path over 4096 bytes"));
    }
    Ok(())
}

pub(crate) fn local_path(path: &ArchivePath) -> Result<LocalPath, Error> {
    check_length(&path.text)?;
    path.stored.as_deref().map_or(Ok(()), check_length)?;
    path_inside(path).ok_or_else(|| Error::UnsafePath {
        name: path.entry_name(),
    })
}

fn path_inside(path: &ArchivePath) -> Option<LocalPath> {
    let parts = parts_inside(&path.text)?;
    let mut renamed = None;
    let mut names = Vec::with_capacity(parts.len());
    for part in &parts {
        let (name, reason) = local_name(part);
        names.push(name);
        renamed = renamed.or(reason);
    }
    Some(LocalPath {
        names,
        path: path.joined(&parts),
        renamed,
    })
}

fn parts_inside(path: &[u8]) -> Option<Vec<&[u8]>> {
    if is_absolute(path) {
        return None;
    }
    let windows_parts = path.split(|byte| matches!(byte, b'/' | b'\\'));
    let windows_parts = windows_parts.filter(|part| !matches!(*part, b"" | b"."));
    if cfg!(windows) && rises_above(0, windows_parts.map(|part| part == b"..")) {
        return None;
    }
    let mut parts = Vec::new();
    for part in path.split(|&byte| byte == b'/') {
        match part {
            b"" | b"." => {}
            b".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts)
}

pub(crate) fn target_steps(target: &[u8]) -> Option<Vec<Step>> {
    if is_absolute(target) {
        return None;
    }
    let steps = target.split(|&byte| byte == b'/' || (cfg!(windows) && byte == b'\\'));
    Some(
        steps
            .filter(|part| !matches!(*part, b"" | b"."))
            .map(|part| match part {
                b".." => Step::Up,
                _ => Step::Into(local_name(part).0),
            })
            .collect(),
    )
}

pub(crate) fn steps_of(link: &Path) -> Option<Vec<Step>> {
    link.components()
        .filter(|component| *component != Component::CurDir)
        .map(|component| match component {
            Component::ParentDir => Some(Step::Up),
            Component::Normal(name) => Some(Step::Into(name.to_owned())),
            _ => None,
        })
        .collect()
}

pub(crate) fn link_text(target: &[u8], steps: &[Step]) -> PathBuf {
    #[cfg(unix)]
    if !target.contains(&0)
        && (!cfg!(target_vendor = "apple") || std::str::from_utf8(target).is_ok())
    {
        use std::os::unix::ffi::OsStrExt;
        return PathBuf::from(std::ffi::OsStr::from_bytes(target));
    }
    #[cfg(not(unix))]
    let _ = target;
    if steps.is_empty() {
        return PathBuf::from(".");
    }
    steps
        .iter()
        .map(|step| match step {
            Step::Up => Path::new(".."),
            Step::Into(name) => Path::new(name),
        })
        .collect()
}

fn is_absolute(path: &[u8]) -> bool {
    match path {
        [b'/', ..] | [b'\\', b'\\', ..] => true,
        [b'\\', ..] => cfg!(windows),
        [drive, b':', b'/' | b'\\', ..] => drive.is_ascii_alphabetic(),
        _ => false,
    }
}

/// Windows reads the target of a link this way: each `..` takes back the name
/// before it, whether or not that name is a link.
pub(crate) fn rises_above(mut depth: usize, mut ups: impl Iterator<Item = bool>) -> bool {
    ups.any(|up| {
        let above = up && depth == 0;
        depth = if up {
            depth.saturating_sub(1)
        } else {
            depth + 1
        };
        above
    })
}

#[cfg(all(unix, not(target_vendor = "apple")))]
fn local_name(name: &[u8]) -> (OsString, Option<RenameReason>) {
    use std::os::unix::ffi::OsStringExt;
    let mut name = name.to_vec();
    let mut reason = None;
    for byte in name.iter_mut().filter(|byte| **byte == 0) {
        *byte = b'_';
        reason = Some(RenameReason::Character);
    }
    (OsString::from_vec(name), reason)
}

#[cfg(not(all(unix, not(target_vendor = "apple"))))]
fn local_name(name: &[u8]) -> (OsString, Option<RenameReason>) {
    let mut text = String::with_capacity(name.len());
    let mut reason = None;
    for chunk in name.utf8_chunks() {
        text.push_str(chunk.valid());
        if !chunk.invalid().is_empty() {
            text.push('_');
            reason = Some(RenameReason::NotUtf8);
        }
    }
    if cfg!(windows) {
        let (changed, windows_reason) = windows_name(&text);
        text = changed;
        reason = reason.or(windows_reason);
    } else if text.contains('\0') {
        text = text.replace('\0', "_");
        reason = reason.or(Some(RenameReason::Character));
    }
    (text.into(), reason)
}

/// Changes a name by the rules of Microsoft's "Naming Files, Paths, and
/// Namespaces".
#[cfg(not(all(unix, not(target_vendor = "apple"))))]
fn windows_name(name: &str) -> (String, Option<RenameReason>) {
    let mut reason = None;
    let mut changed: String = name
        .chars()
        .map(|char| match char {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '\0'..='\x1f' => {
                reason = Some(RenameReason::Character);
                '_'
            }
            _ => char,
        })
        .collect();
    if changed.ends_with(['.', ' ']) {
        changed.pop();
        changed.push('_');
        reason = reason.or(Some(RenameReason::TrailingDotOrSpace));
    }
    if is_device_name(&changed) {
        changed.insert(0, '_');
        reason = reason.or(Some(RenameReason::Reserved));
    }
    (changed, reason)
}

#[cfg(not(all(unix, not(target_vendor = "apple"))))]
fn is_device_name(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    if matches!(&*base, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") {
        return true;
    }
    let number = base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"));
    number.is_some_and(|number| {
        let mut chars = number.chars();
        matches!(
            (chars.next(), chars.next()),
            (Some('1'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
        )
    })
}
