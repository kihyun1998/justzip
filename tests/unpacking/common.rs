use std::fs::{self, File};
use std::io::{Cursor, Read};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use justzip::{Error, Limits, Options, RenameReason, Report, SkipReason, unpack_tar, unpack_zip};

const PREFIX: &str = "justzip-test-";

pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("{PREFIX}{}-{number}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    pub fn list(&self) -> Vec<String> {
        list(&self.0)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let name = self.0.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with(PREFIX) && self.0.parent() == Some(&*std::env::temp_dir()));
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn list(folder: &Path) -> Vec<String> {
    fn walk(folder: &Path, prefix: &str, found: &mut Vec<String>) {
        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let path = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if entry.file_type().unwrap().is_dir() {
                found.push(format!("{path}/"));
                walk(&entry.path(), &format!("{path}/"), found);
            } else {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    walk(folder, "", &mut found);
    found.sort();
    found
}

pub fn fixture(name: &str) -> File {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    File::open(folder.join(name)).unwrap()
}

pub fn options<'a>() -> Options<'a> {
    Options::new(Limits {
        max_bytes: 10_000_000,
        max_files: 1_000,
    })
}

pub fn unpack(tar: Tar, dest: &Path) -> Report {
    try_unpack(tar, dest).unwrap()
}

pub fn try_unpack(tar: Tar, dest: &Path) -> Result<Report, Error> {
    unpack_tar(&tar.finish()[..], dest, options())
}

pub fn skipped(report: &Report) -> Vec<(String, SkipReason)> {
    let skipped = report.skipped().iter();
    skipped
        .map(|entry| (entry.name().to_string(), entry.reason()))
        .collect()
}

/// A tar written field by field, after the table "ustar Header Block" of POSIX
/// pax.
#[derive(Clone, Default)]
pub struct Tar(Vec<u8>);

pub struct Entry<'e> {
    pub kind: u8,
    pub path: &'e [u8],
    pub target: &'e [u8],
    pub mode: u32,
    pub time: u64,
    pub content: &'e [u8],
}

impl Default for Entry<'_> {
    fn default() -> Self {
        Self {
            kind: b'0',
            path: b"",
            target: b"",
            mode: 0o644,
            time: 1_000_000_000,
            content: b"",
        }
    }
}

impl Tar {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn file(self, path: &str, content: &str) -> Self {
        let (path, content) = (path.as_bytes(), content.as_bytes());
        self.entry(Entry {
            path,
            content,
            ..Entry::default()
        })
    }

    pub fn folder(self, path: &str) -> Self {
        self.entry(Entry {
            kind: b'5',
            path: path.as_bytes(),
            mode: 0o755,
            ..Entry::default()
        })
    }

    pub fn symlink(self, path: &str, target: &str) -> Self {
        let (path, target) = (path.as_bytes(), target.as_bytes());
        self.entry(Entry {
            kind: b'2',
            path,
            target,
            mode: 0o777,
            ..Entry::default()
        })
    }

    pub fn hard_link(self, path: &str, target: &str) -> Self {
        let (path, target) = (path.as_bytes(), target.as_bytes());
        self.entry(Entry {
            kind: b'1',
            path,
            target,
            ..Entry::default()
        })
    }

    pub fn pax(self, kind: u8, records: &[(&str, &str)]) -> Self {
        let mut content = String::new();
        for (key, value) in records {
            let rest = format!(" {key}={value}\n");
            let mut length = rest.len();
            while length != rest.len() + length.to_string().len() {
                length = rest.len() + length.to_string().len();
            }
            content.push_str(&format!("{length}{rest}"));
        }
        self.entry(Entry {
            kind,
            path: b"pax",
            content: content.as_bytes(),
            ..Entry::default()
        })
    }

    pub fn entry(self, entry: Entry<'_>) -> Self {
        let size = format!("{:011o}\0", entry.content.len());
        let mut tar = self.header(&entry, size.as_bytes(), |_| {});
        tar.0.extend_from_slice(entry.content);
        tar.0.resize(tar.0.len().next_multiple_of(512), 0);
        tar
    }

    pub fn header(self, entry: &Entry<'_>, size: &[u8], change: fn(&mut [u8])) -> Self {
        let mut block = [0u8; 512];
        let mut put = |at: usize, field: &[u8]| block[at..at + field.len()].copy_from_slice(field);
        put(0, entry.path);
        put(100, format!("{:07o}\0", entry.mode).as_bytes());
        put(124, size);
        put(136, format!("{:011o}\0", entry.time).as_bytes());
        put(148, b"        ");
        put(156, &[entry.kind]);
        put(157, entry.target);
        put(257, b"ustar\x0000");
        change(&mut block);
        let sum: u32 = block.iter().map(|&byte| u32::from(byte)).sum();
        block[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        self.raw(&block)
    }

    pub fn raw(mut self, bytes: &[u8]) -> Self {
        self.0.extend_from_slice(bytes);
        self
    }

    pub fn unfinished(self) -> Vec<u8> {
        self.0
    }

    pub fn finish(self) -> Vec<u8> {
        self.raw(&[0; 1024]).0
    }
}

pub fn at(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

pub fn modified(path: &Path) -> SystemTime {
    fs::symlink_metadata(path).unwrap().modified().unwrap()
}

pub fn bytes(name: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    fixture(name).read_to_end(&mut bytes).unwrap();
    bytes
}

/// A zip written field by field, after sections 4.3.7, 4.3.12 and 4.3.16 of
/// PKWARE's APPNOTE.
#[derive(Clone, Default)]
pub struct Zip {
    data: Vec<u8>,
    directory: Vec<u8>,
    count: u64,
}

pub struct ZipEntry<'e> {
    pub path: &'e [u8],
    pub content: &'e [u8],
    pub host: u8,
    pub flags: u16,
    pub method: u16,
    pub time: u16,
    pub date: u16,
    pub checksum: Option<u32>,
    pub stored_size: Option<u32>,
    pub size: Option<u32>,
    pub attributes: u32,
    pub offset: Option<u32>,
    pub extra: &'e [u8],
}

pub const DOS: u8 = 0;
pub const UNIX: u8 = 3;

impl Default for ZipEntry<'_> {
    fn default() -> Self {
        Self {
            path: b"",
            content: b"",
            host: DOS,
            flags: 0,
            method: 0,
            time: 0,
            date: 0x0021,
            checksum: None,
            stored_size: None,
            size: None,
            attributes: 0,
            offset: None,
            extra: b"",
        }
    }
}

impl Zip {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn file(self, path: &str, content: &str) -> Self {
        let (path, content) = (path.as_bytes(), content.as_bytes());
        self.entry(ZipEntry {
            path,
            content,
            ..ZipEntry::default()
        })
    }

    pub fn unix(self, path: &str, mode: u32, content: &str) -> Self {
        let (path, content) = (path.as_bytes(), content.as_bytes());
        self.entry(ZipEntry {
            path,
            content,
            host: UNIX,
            attributes: mode << 16,
            ..ZipEntry::default()
        })
    }

    pub fn symlink(self, path: &str, target: &str) -> Self {
        self.unix(path, 0o120_777, target)
    }

    pub fn entry(mut self, entry: ZipEntry<'_>) -> Self {
        let offset = self.data.len() as u32;
        let length = entry.content.len() as u32;
        let mut common = Vec::new();
        for field in [entry.flags, entry.method, entry.time, entry.date] {
            common.extend_from_slice(&field.to_le_bytes());
        }
        for field in [
            entry.checksum.unwrap_or_else(|| crc32(entry.content)),
            entry.stored_size.unwrap_or(length),
            entry.size.unwrap_or(length),
        ] {
            common.extend_from_slice(&field.to_le_bytes());
        }
        common.extend_from_slice(&(entry.path.len() as u16).to_le_bytes());

        self.data.extend_from_slice(b"PK\x03\x04\x14\0");
        self.data.extend_from_slice(&common);
        self.data.extend_from_slice(&[0; 2]);
        self.data.extend_from_slice(entry.path);
        self.data.extend_from_slice(entry.content);

        self.directory.extend_from_slice(b"PK\x01\x02\x14");
        self.directory.extend_from_slice(&[entry.host, 20, 0]);
        self.directory.extend_from_slice(&common);
        let extra = entry.extra.len() as u16;
        self.directory.extend_from_slice(&extra.to_le_bytes());
        self.directory.extend_from_slice(&[0; 6]);
        for field in [entry.attributes, entry.offset.unwrap_or(offset)] {
            self.directory.extend_from_slice(&field.to_le_bytes());
        }
        self.directory.extend_from_slice(entry.path);
        self.directory.extend_from_slice(entry.extra);
        self.count += 1;
        self
    }

    pub fn finish(self) -> Vec<u8> {
        let count = self.count as u16;
        let (size, offset) = (self.directory.len() as u32, self.data.len() as u32);
        self.end(|zip| {
            zip.extend_from_slice(b"PK\x05\x06\0\0\0\0");
            for _ in 0..2 {
                zip.extend_from_slice(&count.to_le_bytes());
            }
            for field in [size, offset] {
                zip.extend_from_slice(&field.to_le_bytes());
            }
            zip.extend_from_slice(&[0; 2]);
        })
    }

    pub fn end(self, end: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        let mut zip = [self.data, self.directory].concat();
        end(&mut zip);
        zip
    }

    /// Ends the zip with the records of sections 4.3.14 and 4.3.15, where the
    /// plain end record holds none of the numbers.
    pub fn finish_zip64(self, version_needed: u8, extension: &[u8]) -> Vec<u8> {
        let count = self.count;
        let (size, offset) = (self.directory.len() as u64, self.data.len() as u64);
        self.end(|zip| {
            let at = zip.len() as u64;
            zip.extend_from_slice(b"PK\x06\x06");
            zip.extend_from_slice(&(44 + extension.len() as u64).to_le_bytes());
            zip.extend_from_slice(&[45, 0, version_needed, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            for field in [count, count, size, offset] {
                zip.extend_from_slice(&field.to_le_bytes());
            }
            zip.extend_from_slice(extension);
            zip.extend_from_slice(b"PK\x06\x07\0\0\0\0");
            zip.extend_from_slice(&at.to_le_bytes());
            zip.extend_from_slice(b"\x01\0\0\0PK\x05\x06\0\0\0\0");
            zip.extend_from_slice(&[0xff; 12]);
            zip.extend_from_slice(&[0; 2]);
        })
    }
}

pub fn extra(id: u16, data: &[u8]) -> Vec<u8> {
    let length = data.len() as u16;
    [&id.to_le_bytes(), &length.to_le_bytes(), data].concat()
}

pub fn aes_extra(strength: u8, method: u8) -> Vec<u8> {
    extra(0x9901, &[2, 0, b'A', b'E', strength, method, 0])
}

pub fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

pub fn try_unpack_zip(zip: &[u8], dest: &Path, options: Options<'_>) -> Result<Report, Error> {
    unpack_zip(Cursor::new(zip), dest, options)
}

pub fn unsupported_entries(error: Error) -> Vec<(String, SkipReason)> {
    match error {
        Error::UnsupportedEntries { entries, .. } => entries
            .iter()
            .map(|entry| (entry.name().to_string(), entry.reason()))
            .collect(),
        other => panic!("{other:?}"),
    }
}

pub fn encrypted_entries(error: Error) -> Vec<String> {
    match error {
        Error::PasswordRequired { entries, .. } => {
            entries.iter().map(ToString::to_string).collect()
        }
        other => panic!("{other:?}"),
    }
}

pub const TREE_TIME: u64 = 981_173_106;

pub fn big() -> Vec<u8> {
    (0..100_000u64).map(|i| (i * i / 7 % 251) as u8).collect()
}

pub fn check_tree(dest: &Path, korean: &str) {
    let long_dir = format!("tree/{}/{}/", "d".repeat(60), "e".repeat(60));
    let long_file = format!("{long_dir}{}", "f".repeat(70));
    let mut expected = vec![
        "tree/".to_string(),
        "tree/big.bin".into(),
        format!("tree/{}/", "d".repeat(60)),
        long_dir.clone(),
        long_file.clone(),
        "tree/empty".into(),
        "tree/hard".into(),
        "tree/hello.txt".into(),
        "tree/link".into(),
        "tree/run.sh".into(),
        format!("tree/{korean}"),
    ];
    expected.sort();
    assert_eq!(list(dest), expected);

    let read = |name: &str| fs::read(dest.join(name)).unwrap();
    assert_eq!(read("tree/hello.txt"), b"hello\n");
    assert_eq!(read("tree/hard"), b"hello\n");
    assert_eq!(read("tree/run.sh"), b"#!/bin/sh\necho run\n");
    assert_eq!(read("tree/empty"), b"");
    assert_eq!(read(&long_file), b"long\n");
    assert_eq!(read(&format!("tree/{korean}")), b"korean\n");
    assert!(read("tree/big.bin") == big());
    assert_eq!(
        fs::read_link(dest.join("tree/link")).unwrap(),
        Path::new("hello.txt")
    );
    assert_eq!(read("tree/link"), b"hello\n");

    assert_eq!(modified(&dest.join("tree")), at(1_015_218_367));
    for name in [
        "tree/hello.txt",
        "tree/big.bin",
        "tree/empty",
        &long_dir,
        &long_file,
    ] {
        assert_eq!(modified(&dest.join(name)), at(TREE_TIME), "{name}");
    }
}

pub fn check_permissions(dest: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for (name, executable) in [("tree/run.sh", true), ("tree/hello.txt", false)] {
            let mode = fs::metadata(dest.join(name)).unwrap().permissions().mode();
            assert_eq!(mode & 0o100 != 0, executable, "{name} {mode:o}");
        }
    }
    let _ = dest;
}

pub fn content(size: usize) -> String {
    (0..size)
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect()
}

pub fn stop_after(calls: u32) -> impl FnMut(u64) -> ControlFlow<()> {
    let mut left = calls;
    move |_| {
        if left == 0 {
            return ControlFlow::Break(());
        }
        left -= 1;
        ControlFlow::Continue(())
    }
}

pub fn limited(max_bytes: u64, max_files: u64) -> Options<'static> {
    Options::new(Limits {
        max_bytes,
        max_files,
    })
}

pub const PATHS_THAT_LEAVE: &[&str] = &[
    "../evil",
    "..",
    "a/../../evil",
    "a/b/../../../evil",
    "/evil",
    "//server/share/evil",
    "C:/evil",
    "c:\\evil",
    "\\\\server\\share\\evil",
    #[cfg(windows)]
    "\\evil",
    #[cfg(windows)]
    "..\\evil",
    #[cfg(windows)]
    "a/..\\../evil",
    #[cfg(windows)]
    ".\\..\\evil",
];

pub fn renamed(report: &Report) -> Vec<(String, String, RenameReason)> {
    let renamed = report.renamed().iter();
    renamed
        .map(|entry| {
            let path = entry.path().to_str().unwrap().replace('\\', "/");
            (entry.name().to_string(), path, entry.reason())
        })
        .collect()
}

pub const KOREAN: &[u8] = b"\xc7\xd1\xb1\xdb";

pub fn cp949(name: &[u8]) -> Option<String> {
    let at = name.windows(4).position(|bytes| bytes == KOREAN)?;
    let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).unwrap();
    Some(text(&name[..at]) + "한글" + &text(&name[at + 4..]))
}

pub fn ignores_case(temp: &TempDir) -> bool {
    fs::write(temp.join("probe"), "").unwrap();
    let ignores = temp.join("PROBE").exists();
    fs::remove_file(temp.join("probe")).unwrap();
    ignores
}
