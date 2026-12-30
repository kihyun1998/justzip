#![no_main]

use std::fs;
use std::path::Path;
use std::process;

use justzip::{Limits, Options, unpack_tar};
use libfuzzer_sys::fuzz_target;

const LIMITS: Limits = Limits {
    max_bytes: 1 << 20,
    max_files: 100,
};

fuzz_target!(|input: (bool, &[u8])| {
    let (keep, tar) = input;
    let mut tar = tar.to_vec();
    tar.chunks_exact_mut(512)
        .filter(|block| &block[257..262] == b"ustar")
        .for_each(correct_checksum);

    let around = std::env::temp_dir().join(format!("justzip-fuzz-{}", process::id()));
    fs::create_dir(&around).unwrap();
    fs::write(around.join("beside"), "beside").unwrap();
    let dest = around.join("out");
    let result = unpack_tar(
        &tar[..],
        &dest,
        Options::new(LIMITS).keep_completed_files(keep),
    );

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
});

fn correct_checksum(block: &mut [u8]) {
    block[148..156].fill(b' ');
    let sum: u32 = block.iter().map(|&byte| u32::from(byte)).sum();
    block[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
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
