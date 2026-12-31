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
) {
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
