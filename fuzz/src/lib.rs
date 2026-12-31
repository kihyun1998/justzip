use std::borrow::Cow;
use std::fs;
use std::path::Path;
use std::process;
use std::slice::Chunks;

use justzip::{Error, Limits, Options, Report};

const LIMITS: Limits = Limits {
    max_bytes: 1 << 20,
    max_files: 100,
};

pub fn check_decoding(
    (size, stream): (u8, &[u8]),
    decode: impl Fn(Chunks<'_, u8>, &mut dyn FnMut(&[u8])) -> Result<(), Error>,
) {
    let decoded_in = |size: usize| {
        let mut decoded = Vec::new();
        let result = decode(stream.chunks(size.max(1)), &mut |bytes| {
            decoded.extend_from_slice(bytes);
        });
        result.map(|()| decoded).ok()
    };
    assert!(decoded_in(stream.len()) == decoded_in(size.into()));
}

pub fn check_unpacking(
    keep: bool,
    unpack: impl FnOnce(&Path, Options<'_>) -> Result<Report, Error>,
) -> bool {
    let around = std::env::temp_dir().join(format!("justzip-fuzz-{}", process::id()));
    fs::create_dir(&around).unwrap();
    fs::write(around.join("beside"), "beside").unwrap();
    let dest = around.join("out");
    let lossy = |name: &[u8]| {
        let is_known = name.len() % 2 == 0;
        is_known.then(|| String::from_utf8_lossy(name).into_owned())
    };
    let options = Options::new(LIMITS)
        .keep_completed_files(keep)
        .decode_names(lossy);
    let result = unpack(&dest, options);

    assert_eq!(fs::read(around.join("beside")).unwrap(), b"beside");
    let names = fs::read_dir(&around)
        .unwrap()
        .map(|entry| entry.unwrap().file_name());
    assert!(
        names
            .into_iter()
            .all(|name| name == "beside" || name == "out")
    );
    if dest.exists() {
        assert!(keep || result.is_ok());
        check_links(&dest, &dest.canonicalize().unwrap());
    } else {
        assert!(result.is_err());
    }
    fs::remove_dir_all(&around).unwrap();
    result.is_ok()
}

fn check_links(folder: &Path, root: &Path) {
    for entry in fs::read_dir(folder).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            check_links(&entry.path(), root);
        } else if kind.is_symlink() {
            let target = folder.join(fs::read_link(entry.path()).unwrap());
            let reached = target.canonicalize();
            let reached = reached.or_else(|_| target.parent().unwrap().canonicalize());
            assert!(reached.is_err() || reached.unwrap().starts_with(root));
        }
    }
}

pub struct Entry<'a> {
    pub host: u8,
    pub flags: u16,
    pub method: u16,
    pub mode: u32,
    pub path: &'a [u8],
    pub content: Cow<'a, [u8]>,
    pub extra: Cow<'a, [u8]>,
    pub checksum: u32,
    pub size: u32,
}

pub fn zip_of<'a>(entries: impl IntoIterator<Item = Entry<'a>>) -> Vec<u8> {
    let (mut data, mut directory, mut count) = (Vec::new(), Vec::new(), 0u16);
    for entry in entries {
        let offset = data.len() as u32;
        let mut common = Vec::new();
        common.extend(entry.flags.to_le_bytes());
        common.extend(entry.method.to_le_bytes());
        common.extend([0; 4]);
        common.extend(entry.checksum.to_le_bytes());
        common.extend((entry.content.len() as u32).to_le_bytes());
        common.extend(entry.size.to_le_bytes());
        common.extend((entry.path.len() as u16).to_le_bytes());

        data.extend(b"PK\x03\x04\x14\0");
        data.extend(&common);
        data.extend([0; 2]);
        data.extend(entry.path);
        data.extend(&entry.content[..]);

        directory.extend(b"PK\x01\x02\x14");
        directory.extend([entry.host, 20, 0]);
        directory.extend(&common);
        directory.extend((entry.extra.len() as u16).to_le_bytes());
        directory.extend([0; 6]);
        directory.extend((entry.mode << 16).to_le_bytes());
        directory.extend(offset.to_le_bytes());
        directory.extend(entry.path);
        directory.extend(&entry.extra[..]);
        count = count.wrapping_add(1);
    }
    let (size, offset) = (directory.len() as u32, data.len() as u32);
    data.extend(directory);
    data.extend(b"PK\x05\x06\0\0\0\0");
    data.extend(count.to_le_bytes());
    data.extend(count.to_le_bytes());
    data.extend(size.to_le_bytes());
    data.extend(offset.to_le_bytes());
    data.extend([0; 2]);
    data
}
