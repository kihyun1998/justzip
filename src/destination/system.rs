use std::fs::{self, Metadata, OpenOptions};
use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime};

pub(super) fn metadata(path: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) => match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Ok(None),
            _ => Err(error),
        },
    }
}

#[cfg(unix)]
pub(super) fn permissions(mode: u32) -> u32 {
    mode & 0o777
}

#[cfg(unix)]
pub(super) fn narrow_permissions(folder: &Path, mode: Option<u32>) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(mode) = mode {
        let found = fs::symlink_metadata(folder)?.permissions().mode();
        let narrowed = found & (permissions(mode) | 0o700);
        fs::set_permissions(folder, fs::Permissions::from_mode(narrowed))?;
    }
    Ok(())
}

pub(super) fn make_folder(path: &Path, mode: Option<u32>) -> io::Result<()> {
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
pub(super) fn make_link(target: &Path, link: &Path, _to_folder: bool) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
pub(super) fn make_link(target: &Path, link: &Path, to_folder: bool) -> io::Result<()> {
    if to_folder {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    }
}

/// Makes a link to a folder anew as one. Windows tells links to files and links
/// to folders apart, and every link is made for a file at first, as what it
/// leads to may come later.
pub(super) fn lead_to_folder(link: &Path) -> io::Result<()> {
    let text = fs::read_link(link)?;
    remove_leaf(link)?;
    make_link(&text, link, true)
}

pub(super) fn set_folder_time(path: &Path, modified: SystemTime) {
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

pub(super) fn remove_leaf(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        return fs::remove_dir(path);
    }
    fs::remove_file(path).or_else(|error| fs::remove_dir(path).map_err(|_| error))
}

/// Removes a folder and all in it. The standard library holds every folder on
/// the way down open, so what is nested too deep for that is removed here.
pub(super) fn remove_tree(root: &Path) -> io::Result<()> {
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
pub(super) fn retry<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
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
