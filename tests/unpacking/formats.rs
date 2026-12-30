use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, SystemTime};

use justzip::{Error, GzContent, Report, inspect_gz, unpack_gz, unpack_tar, unpack_tar_gz};

use crate::common::{Entry, Tar, TempDir, at, bytes, fixture, list, modified, options, unpack};

pub const TREE_TIME: u64 = 981_173_106;

pub fn big() -> Vec<u8> {
    (0..100_000u64).map(|i| (i * i / 7 % 251) as u8).collect()
}

fn unpack_single(name: &str) -> (Vec<u8>, SystemTime) {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let report = unpack_gz(fixture(name), &dest, options()).unwrap();
    assert!(report.skipped().is_empty() && report.renamed().is_empty());
    (fs::read(&dest).unwrap(), modified(&dest))
}

#[test]
fn a_single_gz_file_unpacks_with_its_time() {
    let (content, time) = unpack_single("notes.gz");
    assert_eq!(content, b"some notes\n");
    assert_eq!(time, at(1_049_522_828));
}

#[test]
fn a_gz_file_without_a_time_unpacks() {
    let started = SystemTime::now() - Duration::from_secs(60);
    let (content, time) = unpack_single("no-name.gz");
    assert_eq!(content, b"some notes\n");
    assert!(time > started);
}

#[test]
fn every_member_of_a_gz_file_unpacks() {
    assert_eq!(unpack_single("members.gz").0, b"some notes\nand more\n");
}

#[test]
fn a_gz_file_with_every_optional_header_field_unpacks() {
    let (content, time) = unpack_single("all-header-fields.gz");
    assert_eq!(content, b"every optional field\n");
    assert_eq!(time, at(TREE_TIME));
}

#[test]
fn the_name_stored_in_a_gz_file_is_available() {
    for (sample, name) in [
        ("notes.gz", Some("notes.txt")),
        ("all-header-fields.gz", Some("fields.txt")),
        ("no-name.gz", None),
    ] {
        let info = inspect_gz(fixture(sample)).unwrap();
        let stored = info.original_name().map(|name| name.to_string_lossy());
        assert_eq!(stored.as_deref(), name, "{sample}");
    }
}

#[test]
fn a_gz_file_is_recognised_by_its_content_not_its_name() {
    for (sample, content) in [
        ("holds-a-tar.gz", GzContent::Tar),
        ("holds-text.tar.gz", GzContent::File),
        ("gnutar-pax.tar.gz", GzContent::Tar),
        ("members.gz", GzContent::File),
    ] {
        assert_eq!(
            inspect_gz(fixture(sample)).unwrap().content(),
            content,
            "{sample}"
        );
    }
}

fn damaged(result: Result<Report, Error>) -> bool {
    matches!(result, Err(Error::Damaged { .. }))
}

#[test]
fn a_damaged_gz_file_is_refused() {
    let temp = TempDir::new();
    let good = bytes("notes.gz");
    let unpack = |bytes: &[u8]| unpack_gz(bytes, temp.join("out"), options());

    for cut in 0..good.len() {
        assert!(damaged(unpack(&good[..cut])), "cut at {cut}");
    }
    let end = good.len();
    for wrong in [0, 1, end - 8, end - 4] {
        let mut bad = good.clone();
        bad[wrong] ^= 1;
        assert!(damaged(unpack(&bad)), "byte {wrong}");
    }
    let mut bad = bytes("all-header-fields.gz");
    bad[4] ^= 1;
    assert!(damaged(unpack(&bad)), "header checksum");
    assert!(temp.list().is_empty());
}

#[test]
fn a_gz_file_using_what_rfc_1952_reserves_is_unsupported() {
    let temp = TempDir::new();
    for (byte, value) in [(2, 7), (3, 0x20), (3, 0x40), (3, 0x80)] {
        let mut gz = bytes("no-name.gz");
        gz[byte] = value;
        let result = unpack_gz(&gz[..], temp.join("out"), options());
        assert!(
            matches!(result, Err(Error::Unsupported { .. })),
            "{byte} {value}"
        );
    }
}

#[test]
fn zeros_after_a_gz_file_are_ignored_and_anything_else_is_damage() {
    let temp = TempDir::new();
    let mut gz = bytes("notes.gz");
    gz.resize(gz.len() + 1000, 0);
    unpack_gz(&gz[..], temp.join("padded"), options()).unwrap();
    assert_eq!(fs::read(temp.join("padded")).unwrap(), b"some notes\n");

    gz.push(1);
    assert!(damaged(unpack_gz(&gz[..], temp.join("out"), options())));
    let mut gz = bytes("notes.gz");
    gz.extend_from_slice(b"trailing");
    assert!(damaged(unpack_gz(&gz[..], temp.join("out"), options())));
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

#[test]
fn tar_gz_files_made_by_other_tools_unpack_to_the_originals() {
    for sample in [
        "gnutar-ustar",
        "gnutar-gnu",
        "gnutar-pax",
        "bsdtar-pax",
        "python-pax",
    ] {
        let temp = TempDir::new();
        let dest = temp.join("out");
        let archive = fixture(&format!("{sample}.tar.gz"));
        let report = unpack_tar_gz(archive, &dest, options()).expect(sample);
        assert!(
            report.skipped().is_empty(),
            "{sample}: {:?}",
            report.skipped()
        );
        assert!(
            report.renamed().is_empty(),
            "{sample}: {:?}",
            report.renamed()
        );
        check_tree(&dest, "한글.txt");
        check_permissions(&dest);
    }
}

#[test]
fn a_plain_tar_file_unpacks_to_the_originals() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    unpack_tar(fixture("gnutar-ustar.tar"), &dest, options()).unwrap();
    check_tree(&dest, "한글.txt");
    check_permissions(&dest);
}

#[test]
fn a_time_with_a_fraction_is_restored() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    unpack_tar_gz(fixture("gnutar-pax.tar.gz"), &dest, options()).unwrap();
    assert_eq!(
        modified(&dest.join("tree/run.sh")),
        at(TREE_TIME) + Duration::from_nanos(123_456_700)
    );
}

#[test]
fn a_tar_file_made_by_7_zip_unpacks_to_the_originals() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    unpack_tar_gz(fixture("7zip.tar.gz"), &dest, options()).unwrap();
    assert_eq!(list(&dest), ["files/", "files/big.bin", "files/hello.txt"]);
    assert!(fs::read(dest.join("files/big.bin")).unwrap() == big());
    assert_eq!(fs::read(dest.join("files/hello.txt")).unwrap(), b"hello\n");
}

#[test]
fn gnu_sparse_files_of_every_version_unpack_to_the_originals() {
    let mut sparse = vec![0; 600_000];
    for k in 0..30 {
        sparse[k * 16_384..][..4096].fill(b'a' + (k % 26) as u8);
    }
    for sample in ["oldgnu", "pax-0.0", "pax-0.1", "pax-1.0"] {
        let temp = TempDir::new();
        let dest = temp.join("out");
        let archive: File = fixture(&format!("sparse-{sample}.tar.gz"));
        unpack_tar_gz(archive, &dest, options()).expect(sample);
        assert_eq!(list(&dest), ["hole.bin", "sparse.bin"], "{sample}");
        assert!(
            fs::read(dest.join("sparse.bin")).unwrap() == sparse,
            "{sample}"
        );
        assert!(
            fs::read(dest.join("hole.bin")).unwrap() == vec![0; 100_000],
            "{sample}"
        );
        assert_eq!(
            modified(&dest.join("sparse.bin")),
            at(TREE_TIME),
            "{sample}"
        );
    }
}

#[test]
fn a_hard_link_that_records_a_size_may_or_may_not_have_data() {
    let link = Entry {
        kind: b'1',
        path: b"link",
        target: b"file",
        ..Entry::default()
    };
    let with_link = |tar: Tar, size| tar.file("file", "x").header(&link, size, |_| {});
    let (one_block, four_blocks) = (b"00000001000\0", b"00000003001\0");
    let like_a_header = Tar::new().file("data", "").unfinished();
    let pax = Tar::new().pax(b'g', &[("comment", "pax")]);
    let filler = [b'd'; 2048];
    for (case, tar) in [
        (
            "no data",
            with_link(Tar::new(), one_block).file("after", "y"),
        ),
        (
            "no data at the end",
            with_link(Tar::new().file("after", "y"), four_blocks),
        ),
        (
            "data",
            with_link(Tar::new(), one_block)
                .raw(&filler[..512])
                .file("after", "y"),
        ),
        (
            "more data",
            with_link(Tar::new(), four_blocks)
                .raw(&filler)
                .file("after", "y"),
        ),
        (
            "data in the pax format",
            with_link(pax, one_block)
                .raw(&like_a_header)
                .file("after", "y"),
        ),
    ] {
        let temp = TempDir::new();
        let dest = temp.join("out");
        assert!(unpack(tar, &dest).skipped().is_empty(), "{case}");
        assert_eq!(list(&dest), ["after", "file", "link"], "{case}");
        assert_eq!(fs::read(dest.join("link")).unwrap(), b"x", "{case}");
    }
}

fn converted(report: &Report) -> Vec<(String, u8)> {
    let converted = report.converted().iter();
    converted
        .map(|entry| (entry.name().to_string(), entry.type_flag()))
        .collect()
}

#[test]
fn an_entry_of_an_unknown_type_unpacks_as_a_regular_file() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let entry = |kind, path, content| Entry {
        kind,
        path,
        content,
        ..Entry::default()
    };
    let tar = Tar::new()
        .entry(entry(b'Q', b"data", &[1; 700]))
        .entry(entry(b'~', b"empty", b""))
        .entry(entry(b'Q', b"folder/", b""))
        .file("after", "x");
    let report = unpack(tar, &dest);
    assert!(report.skipped().is_empty(), "{report:?}");
    assert_eq!(
        converted(&report),
        [("data".into(), b'Q'), ("empty".into(), b'~')]
    );
    assert_eq!(list(&dest), ["after", "data", "empty", "folder/"]);
    assert_eq!(fs::read(dest.join("data")).unwrap(), [1; 700]);
    assert_eq!(fs::read(dest.join("empty")).unwrap(), b"");
    assert_eq!(modified(&dest.join("data")), at(1_000_000_000));
}

#[test]
fn only_what_is_there_at_the_end_is_reported_as_converted() {
    let temp = TempDir::new();
    let entry = |kind, path| Entry {
        kind,
        path,
        ..Entry::default()
    };
    let tar = Tar::new()
        .entry(entry(b'Q', b"replaced"))
        .file("replaced", "x")
        .file("again", "x")
        .entry(entry(b'Q', b"again"))
        .file("folder/file", "x")
        .entry(entry(b'Q', b"folder"))
        .entry(entry(b'\0', b"old"))
        .entry(entry(b'7', b"contiguous"));
    let report = unpack(tar, &temp.join("out"));
    assert_eq!(converted(&report), [("again".into(), b'Q')]);
}

#[test]
fn headers_of_other_tar_programs_unpack() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let entry = |path| Entry {
        path,
        ..Entry::default()
    };
    let size = b"00000000000\0";
    let tar = Tar::new()
        .header(&entry(b"star"), size, |block| {
            block[345..351].copy_from_slice(b"prefix");
            block[476..488].copy_from_slice(b"07346545000\0");
            block[508..].copy_from_slice(b"tar\0");
        })
        .header(&entry(b"full-star"), size, |block| {
            block[345..476].fill(b's');
            block[476..488].copy_from_slice(b"07346545000\0");
            block[508..].copy_from_slice(b"tar\0");
        })
        .header(&entry(b"ustar"), size, |block| block[345..500].fill(b'p'))
        .header(&entry(b"gnu"), size, |block| {
            block[257..265].copy_from_slice(b"ustar  \0");
            block[345..357].copy_from_slice(b"07346545000\0");
        })
        .header(&entry(b"v7"), size, |block| {
            block[257..265].fill(0);
            block[345..351].copy_from_slice(b"ignore");
        })
        .header(&entry(b"1969"), size, |block| {
            block[136..148].fill(0xff);
            block[147] = 0xf6;
        });
    unpack(tar, &dest);
    let star = "s".repeat(131) + "/full-star";
    let ustar = "p".repeat(155) + "/ustar";
    for path in ["prefix/star", &star, &ustar, "gnu", "v7"] {
        assert!(dest.join(path).is_file(), "{path}");
    }
    let before = SystemTime::UNIX_EPOCH - Duration::from_secs(10);
    assert_eq!(modified(&dest.join("1969")), before);
}

#[test]
fn a_checksum_over_signed_bytes_is_accepted() {
    let temp = TempDir::new();
    let mut tar = Tar::new().file("\u{e9}", "").finish();
    let bytes = tar[..148].iter().chain(b"        ").chain(&tar[156..512]);
    let sum: i32 = bytes.map(|&byte| i32::from(byte as i8)).sum();
    tar[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    unpack_tar(&tar[..], temp.join("out"), options()).unwrap();
    assert_eq!(list(&temp.join("out")), ["\u{e9}"]);
}

#[test]
fn a_gz_name_of_no_reasonable_length_is_unsupported() {
    let mut gz = vec![0x1f, 0x8b, 8, 8, 0, 0, 0, 0, 0, 3];
    gz.resize(100_000, b'n');
    assert!(matches!(
        inspect_gz(&gz[..]),
        Err(Error::Unsupported { .. })
    ));
}
