use std::fs;
use std::io::{Cursor, Seek, SeekFrom};
use std::ops::ControlFlow;
use std::path::Path;
use std::time::Duration;

use justzip::{Error, Limit, LocalTime, RenameReason, Report, SkipReason, unpack_zip};

use crate::common::{
    DOS, KOREAN, PATHS_THAT_LEAVE, TREE_TIME, TempDir, UNIX, Zip, ZipEntry, at, big, bytes,
    check_permissions, check_tree, content, cp949, crc32, extra, fixture, ignores_case, limited,
    list, modified, options, renamed, skipped, stop_after, try_unpack_zip,
};

const SYMBOLIC_LINK: u32 = 0o120_777 << 16;

fn unpack(zip: Zip, dest: &Path) -> Report {
    try_unpack_zip(&zip.finish(), dest, options()).unwrap()
}

fn refused(zip: &[u8]) -> Error {
    let temp = TempDir::new();
    let options = options().keep_completed_files(true);
    let error = try_unpack_zip(zip, &temp.join("out"), options).unwrap_err();
    assert!(temp.list().is_empty(), "{error:?}");
    error
}

fn is_damaged(zip: &[u8]) -> bool {
    match refused(zip) {
        Error::Damaged { .. } => true,
        Error::Unsupported { .. } => false,
        other => panic!("{other:?}"),
    }
}

fn unsupported_entries(error: Error) -> Vec<(String, SkipReason)> {
    match error {
        Error::UnsupportedEntries { entries, .. } => entries
            .iter()
            .map(|entry| (entry.name().to_string(), entry.reason()))
            .collect(),
        other => panic!("{other:?}"),
    }
}

fn encrypted_entries(error: Error) -> Vec<String> {
    match error {
        Error::PasswordRequired { entries, .. } => {
            entries.iter().map(ToString::to_string).collect()
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_zip_made_by_info_zip_unpacks_to_the_originals() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let report = unpack_zip(fixture("infozip.zip"), &dest, options()).unwrap();
    assert!(report.skipped().is_empty() && report.renamed().is_empty());
    check_tree(&dest, "한글.txt");
    check_permissions(&dest);
}

#[test]
fn a_zip_made_by_python_unpacks_to_the_originals() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let report = unpack_zip(fixture("python.zip"), &dest, options()).unwrap();
    assert!(report.skipped().is_empty() && report.renamed().is_empty());
    assert_eq!(list(&dest).len(), 10);
    assert!(fs::read(dest.join("tree/big.bin")).unwrap() == big());
    assert_eq!(fs::read(dest.join("tree/한글.txt")).unwrap(), b"korean\n");
    assert_eq!(modified(&dest.join("tree/hello.txt")), at(TREE_TIME));
    check_permissions(&dest);
}

#[test]
fn a_zip_made_by_the_tar_of_windows_unpacks_to_the_originals() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let options = options().decode_names(cp949);
    let report = unpack_zip(fixture("bsdtar.zip"), &dest, options).unwrap();
    assert!(report.skipped().is_empty() && report.renamed().is_empty());
    assert!(fs::read(dest.join("tree/big.bin")).unwrap() == big());
    assert_eq!(fs::read(dest.join("tree/empty")).unwrap(), b"");
    assert_eq!(fs::read(dest.join("tree/한글.txt")).unwrap(), b"korean\n");
    assert_eq!(
        fs::read_link(dest.join("tree/link")).unwrap(),
        Path::new("hello.txt")
    );
    assert_eq!(modified(&dest.join("tree/run.sh")), at(TREE_TIME));
}

#[test]
fn a_zip_made_by_windows_powershell_unpacks_to_the_originals() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let report = unpack_zip(fixture("powershell-5.1.zip"), &dest, options()).unwrap();
    assert!(report.skipped().is_empty() && report.renamed().is_empty());
    assert_eq!(
        list(&dest),
        [
            "top/",
            "top/empty/",
            "top/folder/",
            "top/folder/한글.txt",
            "top/hello.txt"
        ]
    );
    assert_eq!(fs::read(dest.join("top/hello.txt")).unwrap(), b"hello\n");
    let korean = fs::read(dest.join("top/folder/한글.txt")).unwrap();
    assert_eq!(korean, b"korean\n");
}

fn check_files(dest: &Path, korean: &str) {
    let expected =
        ["", "big.bin", "far.bin", "hello.txt", korean].map(|name| format!("files/{name}"));
    assert_eq!(list(dest), expected);
    let read = |name: &str| fs::read(dest.join("files").join(name)).unwrap();
    assert!(read("big.bin") == big());
    assert_eq!(read("hello.txt"), b"hello\n");
    assert_eq!(read(korean), b"korean\n");
    let far = read("far.bin");
    let start = &far[..3_000];
    let expected = [start, &[0; 60_000], start, &[b'x'; 100_000], start].concat();
    assert!(far == expected);
    assert_eq!(crc32(start), 0xfdbb_e5a6);
}

#[test]
fn a_deflate64_zip_made_by_7_zip_unpacks_to_the_originals() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let report = unpack_zip(fixture("7zip-deflate64.zip"), &dest, options()).unwrap();
    assert!(report.skipped().is_empty() && report.renamed().is_empty());
    check_files(&dest, "한글.txt");
    assert_eq!(modified(&dest.join("files/big.bin")), at(TREE_TIME));
    assert_eq!(modified(&dest.join("files")), at(TREE_TIME));
}

#[test]
fn the_apps_decoder_reads_the_names_windows_explorer_writes() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let mut seen = Vec::new();
    let options = options().decode_names(|name| {
        seen.push(name.to_vec());
        cp949(name)
    });
    let report = unpack_zip(fixture("explorer-cp949.zip"), &dest, options).unwrap();
    assert!(report.skipped().is_empty() && report.renamed().is_empty());
    check_files(&dest, "한글.txt");
    assert_eq!(seen, [[b"files/", KOREAN, b".txt"].concat()]);
}

#[test]
fn names_that_are_not_utf_8_are_read_as_code_page_437_without_a_decoder() {
    let temp = TempDir::new();
    unpack_zip(fixture("explorer-cp949.zip"), temp.join("out"), options()).unwrap();
    check_files(&temp.join("out"), "\u{255f}\u{2564}\u{2592}\u{2588}.txt");

    let zip = Zip::new().entry(ZipEntry {
        path: b"\x80\x9c\xe1\xff",
        ..ZipEntry::default()
    });
    let decoder = options().decode_names(|_| None);
    try_unpack_zip(&zip.finish(), &temp.join("none"), decoder).unwrap();
    assert_eq!(list(&temp.join("none")), ["\u{c7}\u{a3}\u{df}\u{a0}"]);
}

fn unicode_path(version: u8, stored: &[u8], name: &[u8]) -> Vec<u8> {
    let checksum = crc32(stored).to_le_bytes();
    extra(0x7075, &[&[version], &checksum[..], name].concat())
}

#[test]
fn utf_8_names_are_told_from_others() {
    let name = "한.txt".as_bytes();
    let wrong_checksum = unicode_path(1, b"other", b"wrong");
    for (case, stored, flags, field, expected) in [
        ("from the bytes", name, 0, vec![], "한.txt"),
        ("from the flag", name, 0x800, vec![], "한.txt"),
        (
            "from the field",
            KOREAN,
            0,
            unicode_path(1, KOREAN, name),
            "한.txt",
        ),
        (
            "a field of ASCII bytes",
            b"_",
            0,
            unicode_path(1, b"_", name),
            "한.txt",
        ),
        (
            "a field for another name",
            KOREAN,
            0,
            wrong_checksum,
            "decoded",
        ),
        (
            "a field of another version",
            KOREAN,
            0,
            unicode_path(2, KOREAN, name),
            "decoded",
        ),
        (
            "a field that is not UTF-8",
            KOREAN,
            0,
            unicode_path(1, KOREAN, b"\xff"),
            "decoded",
        ),
        (
            "a field cut short",
            KOREAN,
            0,
            extra(0x7075, b"\x01\0"),
            "decoded",
        ),
    ] {
        let temp = TempDir::new();
        let zip = Zip::new().entry(ZipEntry {
            path: stored,
            flags,
            extra: &field,
            ..ZipEntry::default()
        });
        let options = options().decode_names(|_| Some("decoded".into()));
        try_unpack_zip(&zip.finish(), &temp.join("out"), options).unwrap();
        assert_eq!(list(&temp.join("out")), [expected], "{case}");
    }
}

#[test]
fn a_path_that_leaves_the_destination_is_found_before_anything_is_written() {
    for path in PATHS_THAT_LEAVE {
        for (attributes, flags) in [(0, 0), (SYMBOLIC_LINK, 0), (0o060_644 << 16, 0), (0, 1)] {
            let zip = Zip::new().file("good", "good").entry(ZipEntry {
                path: path.as_bytes(),
                host: UNIX,
                attributes,
                flags,
                ..ZipEntry::default()
            });
            let temp = TempDir::new();
            fs::create_dir(temp.join("around")).unwrap();
            let options = options()
                .keep_completed_files(true)
                .skip_unreadable_entries(true);
            match try_unpack_zip(&zip.finish(), &temp.join("around/out"), options) {
                Err(Error::UnsafePath { name, .. }) => {
                    assert_eq!(name.as_bytes(), path.as_bytes());
                }
                other => panic!("{path}: {other:?}"),
            }
            assert_eq!(temp.list(), ["around/"], "{path}");
        }
    }
}

#[test]
fn a_decoded_name_that_leaves_the_destination_is_found_before_anything_is_written() {
    let temp = TempDir::new();
    let zip = Zip::new().file("good", "").entry(ZipEntry {
        path: b"\xff",
        ..ZipEntry::default()
    });
    let options = options()
        .keep_completed_files(true)
        .decode_names(|_| Some("../evil".into()));
    let result = try_unpack_zip(&zip.finish(), &temp.join("out"), options);
    assert!(matches!(result, Err(Error::UnsafePath { .. })));
    assert!(temp.list().is_empty());
}

#[test]
fn a_path_with_backslashes_made_on_windows_cannot_leave_the_destination() {
    for (path, read_as) in [
        ("..\\evil", "../evil"),
        ("a\\..\\..\\evil", "a/../../evil"),
        ("\\evil", "/evil"),
        ("C:\\evil", "C:/evil"),
        ("..\\", "../"),
    ] {
        let zip = Zip::new().file("good", "good").file(path, "");
        let error = refused(&zip.finish());
        let Error::UnsafePath { name, .. } = error else {
            panic!("{path}: {error:?}");
        };
        assert_eq!(name.to_string(), read_as);
    }
}

#[test]
fn a_backslash_separates_folders_only_where_windows_wrote_it_for_that() {
    let field = unicode_path(1, b"_", "폴더\\file".as_bytes());
    let entry = |host, path, extra| ZipEntry {
        host,
        path,
        extra,
        ..ZipEntry::default()
    };
    let changed = |name: &str| match cfg!(windows) {
        true => name.replace('\\', "_"),
        false => name.to_string(),
    };
    for (case, entry, expected) in [
        (
            "MS-DOS",
            entry(DOS, b"a\\b", b""),
            vec!["a/".into(), "a/b".into()],
        ),
        ("a folder", entry(DOS, b"a\\", b""), vec!["a/".into()]),
        (
            "from the field",
            entry(DOS, b"_", &field),
            vec!["폴더/".into(), "폴더/file".into()],
        ),
        ("Unix", entry(UNIX, b"a\\b", b""), vec![changed("a\\b")]),
        (
            "with a slash",
            entry(DOS, b"a/b\\c", b""),
            vec!["a/".into(), changed("a/b\\c")],
        ),
    ] {
        let temp = TempDir::new();
        unpack(Zip::new().entry(entry), &temp.join("out"));
        assert_eq!(list(&temp.join("out")), expected, "{case}");
    }
}

#[test]
fn a_folder_stays_one_where_the_decoder_drops_its_slash() {
    let temp = TempDir::new();
    let zip = Zip::new().entry(ZipEntry {
        path: b"\xff/",
        ..ZipEntry::default()
    });
    let options = options().decode_names(|_| Some("folder".into()));
    try_unpack_zip(&zip.finish(), &temp.join("out"), options).unwrap();
    assert_eq!(list(&temp.join("out")), ["folder/"]);
}

#[test]
fn half_a_character_is_not_taken_for_a_backslash() {
    let so = b"\x83\x5c";
    let zip = |path: &[u8]| {
        let entry = ZipEntry {
            path,
            content: b"x",
            ..ZipEntry::default()
        };
        Zip::new().entry(entry).finish()
    };
    let shift_jis = |name: &[u8]| {
        let rest = name.strip_prefix(so)?;
        Some(format!("ソ{}", std::str::from_utf8(rest).ok()?))
    };
    let temp = TempDir::new();
    for (name, path, expected) in [
        ("a", &b"\x83\x5c"[..], vec!["ソ"]),
        ("b", b"\x83\x5c\\x", vec!["ソ/", "ソ/x"]),
    ] {
        let options = options().decode_names(shift_jis);
        try_unpack_zip(&zip(path), &temp.join(name), options).unwrap();
        assert_eq!(list(&temp.join(name)), expected);
    }
    try_unpack_zip(&zip(so), &temp.join("none"), options()).unwrap();
    let name = if cfg!(windows) { "â_" } else { "â\\" };
    assert_eq!(list(&temp.join("none")), [name]);
}

fn skipping(zip: &[u8]) -> (Vec<(String, SkipReason)>, Vec<String>) {
    let temp = TempDir::new();
    let options = options().skip_unreadable_entries(true);
    let report = try_unpack_zip(zip, &temp.join("out"), options).unwrap();
    (skipped(&report), list(&temp.join("out")))
}

#[test]
fn an_unsupported_method_is_reported_before_anything_is_written() {
    let zip = bytes("7zip-lzma.zip");
    let lzma = [("files/big.bin".to_string(), SkipReason::UnsupportedMethod)];
    assert_eq!(unsupported_entries(refused(&zip)), lzma);
    let (skipped, files) = skipping(&zip);
    assert_eq!(skipped, lzma);
    assert_eq!(files, ["files/", "files/hello.txt", "plain.txt"]);
}

#[test]
fn an_encrypted_entry_is_reported_before_anything_is_written() {
    let zip = bytes("7zip-encrypted.zip");
    assert_eq!(
        encrypted_entries(refused(&zip)),
        ["aes.txt", "zipcrypto.txt"]
    );
    let (skipped, files) = skipping(&zip);
    let reason = SkipReason::PasswordRequired;
    assert_eq!(
        skipped,
        [("aes.txt".into(), reason), ("zipcrypto.txt".into(), reason)]
    );
    assert_eq!(files, ["plain.txt"]);
}

#[test]
fn what_no_password_would_open_is_not_reported_as_encrypted() {
    let aes = |method: u8| extra(0x9901, &[2, 0, b'A', b'E', 3, method, 0]);
    let entry = |path, flags, method, extra| ZipEntry {
        path,
        flags,
        method,
        extra,
        content: b"twelve bytes and more",
        ..ZipEntry::default()
    };
    let (aes_deflate, aes_lzma) = (aes(8), aes(14));
    let (method, encryption) = (
        SkipReason::UnsupportedMethod,
        SkipReason::UnsupportedEncryption,
    );
    let zip = Zip::new()
        .file("plain", "x")
        .entry(entry(b"strong", 0x41, 8, b""))
        .entry(entry(b"encrypted lzma", 1, 14, b""))
        .entry(entry(b"aes lzma", 1, 99, &aes_lzma))
        .entry(entry(b"aes of no known kind", 1, 99, b""))
        .entry(entry(b"99 without encryption", 0, 99, &aes_deflate))
        .file("after", "y");
    let expected = [
        ("strong".to_string(), encryption),
        ("encrypted lzma".into(), method),
        ("aes lzma".into(), method),
        ("aes of no known kind".into(), method),
        ("99 without encryption".into(), method),
    ];
    let bytes = zip.clone().finish();
    assert_eq!(unsupported_entries(refused(&bytes)), expected);
    let (skipped, files) = skipping(&bytes);
    assert_eq!(skipped, expected);
    assert_eq!(files, ["after", "plain"]);

    let zip = zip
        .entry(entry(b"zipcrypto", 1, 9, b""))
        .entry(entry(b"aes", 1, 99, &aes_deflate));
    assert_eq!(
        encrypted_entries(refused(&zip.finish())),
        ["zipcrypto", "aes"]
    );
}

#[test]
fn a_folder_that_is_marked_as_encrypted_is_made() {
    let temp = TempDir::new();
    let zip = Zip::new().entry(ZipEntry {
        path: b"folder/",
        flags: 1,
        method: 99,
        ..ZipEntry::default()
    });
    assert!(unpack(zip, &temp.join("out")).skipped().is_empty());
    assert_eq!(list(&temp.join("out")), ["folder/"]);
}

#[test]
fn of_two_zip_entries_with_one_name_the_later_remains() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let zip = Zip::new()
        .file("file", "old and longer")
        .symlink("link", "file")
        .file("./file", "new")
        .file("link", "no link");
    assert!(unpack(zip, &dest).skipped().is_empty());
    assert_eq!(fs::read(dest.join("file")).unwrap(), b"new");
    assert_eq!(fs::read(dest.join("link")).unwrap(), b"no link");
    assert_eq!(list(&dest), ["file", "link"]);
}

#[test]
fn of_two_zip_names_that_are_read_as_one_the_first_is_kept() {
    let entry = |path, content, extra| ZipEntry {
        path,
        content,
        extra,
        ..ZipEntry::default()
    };
    let temp = TempDir::new();
    let ignores_case = ignores_case(&temp);
    let field = |name| unicode_path(1, b"_", name);
    let (upper, lower) = (field(b"A"), field(b"a"));
    for (case, zip, expected, count) in [
        (
            "by the decoder",
            Zip::new()
                .entry(entry(b"\xfe", b"first", b""))
                .entry(entry(b"\xff", b"second", b"")),
            "decoded",
            1,
        ),
        (
            "by their backslashes",
            Zip::new().file("a/b", "first").file("a\\b", "second"),
            "a/b",
            1,
        ),
        (
            "by the file system",
            Zip::new()
                .entry(entry(b"_", b"first", &upper))
                .entry(entry(b"_", b"second", &lower)),
            "A",
            usize::from(ignores_case),
        ),
    ] {
        let dest = temp.join(case);
        let options = options().decode_names(|_| Some("decoded".into()));
        let report = try_unpack_zip(&zip.finish(), &dest, options).unwrap();
        assert_eq!(report.skipped().len(), count, "{case}");
        assert!((report.skipped().iter()).all(|entry| entry.reason() == SkipReason::NameTaken));
        assert_eq!(fs::read(dest.join(expected)).unwrap(), b"first", "{case}");
    }
}

#[test]
fn an_entry_that_cannot_be_unpacked_does_not_take_the_place_of_an_earlier_one() {
    let temp = TempDir::new();
    let zip = Zip::new().file("file", "kept").entry(ZipEntry {
        path: b"file",
        method: 14,
        ..ZipEntry::default()
    });
    let options = options().skip_unreadable_entries(true);
    let report = try_unpack_zip(&zip.finish(), &temp.join("out"), options).unwrap();
    assert_eq!(report.skipped().len(), 1);
    assert_eq!(fs::read(temp.join("out/file")).unwrap(), b"kept");
}

#[test]
fn names_in_a_zip_follow_the_rules_for_those_in_a_tar() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let ignores_case = ignores_case(&temp);
    let zip = Zip::new()
        .file("A.txt", "first")
        .file("a.txt", "second")
        .file("a:b.txt", "")
        .file("CON.txt", "")
        .file("dot.", "");
    let report = unpack(zip, &dest);
    assert_eq!(fs::read(dest.join("A.txt")).unwrap(), b"first");
    let taken = [("a.txt".to_string(), SkipReason::NameTaken)];
    assert_eq!(skipped(&report), taken[usize::from(!ignores_case)..]);
    if cfg!(windows) {
        let expected = [
            ("CON.txt", "_CON.txt", RenameReason::Reserved),
            ("a:b.txt", "a_b.txt", RenameReason::Character),
            ("dot.", "dot_", RenameReason::TrailingDotOrSpace),
        ];
        assert_eq!(
            renamed(&report),
            expected.map(|(name, path, reason)| (name.into(), path.into(), reason))
        );
    } else {
        assert!(report.renamed().is_empty());
    }
}

#[test]
fn a_name_with_a_zero_byte_is_changed() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let report = unpack(Zip::new().file("a\0b", "x").symlink("link", "a\0b"), &dest);
    let character = RenameReason::Character;
    assert_eq!(renamed(&report), [("a\0b".into(), "a_b".into(), character)]);
    assert!(report.skipped().is_empty());
    assert_eq!(fs::read(dest.join("link")).unwrap(), b"x");
}

#[test]
fn a_path_no_system_can_store_is_found_before_anything_is_written() {
    let zip = Zip::new().file("good", "").file(&"n/".repeat(2_049), "");
    assert!(!is_damaged(&zip.finish()));
}

#[test]
fn a_file_without_a_name_is_found_before_anything_is_written() {
    for name in ["", ".", "a/.."] {
        assert!(is_damaged(
            &Zip::new().file("good", "").file(name, "x").finish()
        ));
    }
    let temp = TempDir::new();
    unpack(Zip::new().file("./", "").file("a", ""), &temp.join("out"));
    assert_eq!(list(&temp.join("out")), ["a"]);
}

#[test]
fn links_in_a_zip_are_held_to_the_rules_for_those_in_a_tar() {
    let temp = TempDir::new();
    fs::write(temp.join("secret"), "secret").unwrap();
    let dest = temp.join("out");
    let zip = Zip::new()
        .symlink("before", "folder/file")
        .file("folder/file", "x")
        .symlink("outside", "../secret")
        .symlink("absolute", "/etc/hosts")
        .symlink("up", "folder/..")
        .symlink("chained", "up/..")
        .symlink("empty", "")
        .symlink("longest", &("./".repeat(2_042) + "folder/file"))
        .symlink("too-long", &("./".repeat(2_043) + "folder/file"))
        .unix("darwin", 0o120_777, "folder");
    let report = unpack(zip, &dest);
    let (outside, refused) = (SkipReason::LinkOutside, SkipReason::LinkRefused);
    let mut skipped = skipped(&report);
    if cfg!(target_vendor = "apple") {
        skipped.retain(|(name, _)| name != "longest");
    }
    assert_eq!(
        skipped,
        [
            ("outside".into(), outside),
            ("absolute".into(), outside),
            ("chained".into(), outside),
            ("empty".into(), refused),
            ("too-long".into(), refused),
        ]
    );
    assert_eq!(fs::read(dest.join("before")).unwrap(), b"x");
    assert_eq!(fs::read(dest.join("darwin/file")).unwrap(), b"x");
    assert_eq!(fs::read(temp.join("secret")).unwrap(), b"secret");
}

#[test]
fn nothing_in_a_zip_is_written_through_a_link_that_points_outside() {
    let temp = TempDir::new();
    fs::create_dir(temp.join("victim")).unwrap();
    let zip = Zip::new()
        .symlink("link", "../victim")
        .file("link/evil", "x");
    unpack(zip, &temp.join("out"));
    assert_eq!(
        temp.list(),
        ["out/", "out/link/", "out/link/evil", "victim/"]
    );
}

#[test]
fn links_in_a_zip_follow_the_names_that_were_decoded() {
    let temp = TempDir::new();
    let zip = |flags| {
        let entry = |path, content, attributes| ZipEntry {
            path,
            content,
            flags,
            host: UNIX,
            attributes,
            ..ZipEntry::default()
        };
        Zip::new()
            .entry(entry(KOREAN, b"x", 0))
            .entry(entry(b"link", KOREAN, SYMBOLIC_LINK))
            .finish()
    };
    let decoder = options().decode_names(cp949);
    try_unpack_zip(&zip(0), &temp.join("cp949"), decoder).unwrap();
    assert_eq!(list(&temp.join("cp949")), ["link", "한글"]);
    assert_eq!(fs::read(temp.join("cp949/link")).unwrap(), b"x");
    try_unpack_zip(&zip(0), &temp.join("cp437"), options()).unwrap();
    assert_eq!(fs::read(temp.join("cp437/link")).unwrap(), b"x");
}

#[test]
fn only_a_whole_link_target_is_decoded() {
    let temp = TempDir::new();
    let zip = Zip::new().file("file", "").entry(ZipEntry {
        path: b"link",
        content: &[0xff; 5_000],
        host: UNIX,
        attributes: SYMBOLIC_LINK,
        ..ZipEntry::default()
    });
    let options = options().decode_names(|_| Some("file".into()));
    let report = try_unpack_zip(&zip.finish(), &temp.join("out"), options).unwrap();
    assert_eq!(skipped(&report), [("link".into(), SkipReason::LinkRefused)]);
}

#[test]
fn the_kind_of_an_entry_comes_from_its_attributes_and_its_name() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let dos_folder = |path, content| ZipEntry {
        path,
        content,
        host: DOS,
        attributes: 0x10,
        ..ZipEntry::default()
    };
    let zip = Zip::new()
        .file("slash/", "")
        .unix("unix-folder", 0o040_755, "")
        .entry(dos_folder(b"dos-folder", b""))
        .entry(dos_folder(b"dos-file", b"x"))
        .entry(ZipEntry {
            path: b"unix-file",
            host: UNIX,
            attributes: 0o100_644 << 16 | 0x10,
            ..ZipEntry::default()
        })
        .entry(ZipEntry {
            path: b"darwin",
            content: b"slash",
            host: 19,
            attributes: SYMBOLIC_LINK,
            ..ZipEntry::default()
        })
        .entry(ZipEntry {
            path: b"link-of-dos",
            content: b"slash",
            attributes: SYMBOLIC_LINK,
            ..ZipEntry::default()
        })
        .unix("pipe", 0o010_644, "from a pipe")
        .unix("character", 0o020_644, "")
        .unix("block", 0o060_644, "")
        .unix("socket", 0o140_644, "")
        .unix("no-type", 0o644, "x");
    let report = unpack(zip, &dest);
    let special = SkipReason::Special;
    assert_eq!(
        skipped(&report),
        ["character", "block", "socket"].map(|name| (name.to_string(), special))
    );
    assert_eq!(
        list(&dest),
        [
            "darwin",
            "dos-file",
            "dos-folder/",
            "link-of-dos",
            "no-type",
            "pipe",
            "slash/",
            "unix-file",
            "unix-folder/"
        ]
    );
    let is_link = |name: &str| fs::symlink_metadata(dest.join(name)).unwrap().is_symlink();
    assert!(is_link("darwin") && !is_link("link-of-dos"));
    assert_eq!(fs::read(dest.join("pipe")).unwrap(), b"from a pipe");
}

#[test]
fn a_folder_with_content_is_damaged() {
    assert!(is_damaged(
        &Zip::new().file("good", "").file("a/", "x").finish()
    ));
    let temp = TempDir::new();
    let java = ZipEntry {
        path: b"a/",
        method: 8,
        content: b"\x03\0",
        size: Some(0),
        checksum: Some(0),
        ..ZipEntry::default()
    };
    unpack(Zip::new().entry(java), &temp.join("out"));
    assert_eq!(list(&temp.join("out")), ["a/"]);
}

#[cfg(unix)]
#[test]
fn permissions_come_from_unix_attributes_without_setuid() {
    use std::os::unix::fs::PermissionsExt;
    let temp = TempDir::new();
    let dest = temp.join("out");
    let zip = Zip::new()
        .unix("run", 0o106_755, "")
        .unix("private", 0o100_600, "")
        .entry(ZipEntry {
            path: b"dos",
            attributes: 0o100_700 << 16,
            ..ZipEntry::default()
        });
    unpack(zip.unix("no-mode", 0, ""), &dest);
    let mode = |name: &str| {
        let metadata = fs::metadata(dest.join(name)).unwrap();
        metadata.permissions().mode() & 0o7777
    };
    assert_eq!(mode("run") & 0o7700, 0o700);
    assert_eq!(mode("private"), 0o600);
    assert_eq!(mode("dos") & 0o7700, 0o600);
    assert_eq!(mode("no-mode"), mode("dos"));
}

fn ntfs(ticks: u64) -> Vec<u8> {
    let start = [0, 0, 0, 0, 1, 0, 24, 0];
    let times = [&start, &ticks.to_le_bytes()[..], &[0; 16]].concat();
    extra(0x000a, &times)
}

#[test]
fn times_come_from_the_most_precise_field() {
    let unix = |id, times: &[i32]| {
        let times: Vec<u8> = times.iter().flat_map(|time| time.to_le_bytes()).collect();
        extra(id, &times)
    };
    let extended =
        |flags: u8, time: i32| extra(0x5455, &[&[flags], &time.to_le_bytes()[..]].concat());
    let ticks = (TREE_TIME + 11_644_473_600) * 10_000_000;
    let dos = 1_000_000_000 / 2 * 2;
    for (case, field, expected) in [
        ("only the MS-DOS time", vec![], dos),
        ("extended", extended(1, 1_100_000_000), 1_100_000_000),
        ("extended without a time", extra(0x5455, &[0]), dos),
        ("extended, of the access", extended(2, 1_100_000_000), dos),
        ("NTFS", ntfs(ticks), TREE_TIME),
        ("NTFS, not set", ntfs(0), dos),
        (
            "Info-ZIP's old one",
            unix(0x5855, &[1, 1_100_000_000]),
            1_100_000_000,
        ),
        (
            "PKWARE's Unix",
            unix(0x000d, &[1, 1_100_000_000, 0]),
            1_100_000_000,
        ),
        (
            "NTFS and extended",
            [ntfs(ticks), extended(1, 1_100_000_000)].concat(),
            TREE_TIME,
        ),
        (
            "after an unknown field",
            [extra(0xcafe, b"abc"), extended(1, 1_100_000_000)].concat(),
            1_100_000_000,
        ),
        (
            "after a malformed field",
            [&extended(1, 1_100_000_000)[..], &[1, 0, 9, 0, 1]].concat(),
            1_100_000_000,
        ),
    ] {
        let temp = TempDir::new();
        let zip = Zip::new().entry(ZipEntry {
            path: b"file",
            time: 1 << 11 | 46 << 5 | 20,
            date: 21 << 9 | 9 << 5 | 9,
            extra: &field,
            ..ZipEntry::default()
        });
        unpack(zip, &temp.join("out"));
        assert_eq!(modified(&temp.join("out/file")), at(expected), "{case}");
    }
}

#[test]
fn an_ntfs_time_keeps_its_fraction() {
    let temp = TempDir::new();
    let ticks = (TREE_TIME + 11_644_473_600) * 10_000_000 + 1_234_567;
    let zip = Zip::new().entry(ZipEntry {
        path: b"file",
        extra: &ntfs(ticks),
        ..ZipEntry::default()
    });
    unpack(zip, &temp.join("out"));
    let expected = at(TREE_TIME) + std::time::Duration::from_nanos(123_456_700);
    assert_eq!(modified(&temp.join("out/file")), expected);
}

#[test]
fn the_app_tells_which_moment_a_time_without_a_zone_is() {
    let korea = |time: LocalTime| time.as_utc().checked_sub(Duration::from_secs(9 * 3_600));
    let temp = TempDir::new();
    for (sample, files) in [
        ("explorer-cp949.zip", ["files/hello.txt", "files/big.bin"]),
        (
            "powershell-5.1.zip",
            ["top/hello.txt", "top/folder/한글.txt"],
        ),
    ] {
        let dest = temp.join(sample);
        unpack_zip(fixture(sample), &dest, options().read_local_times(korea)).unwrap();
        for file in files {
            assert_eq!(modified(&dest.join(file)), at(TREE_TIME), "{file}");
        }
    }
}

#[test]
fn the_app_is_asked_for_each_time_that_names_no_zone() {
    let extended = extra(
        0x5455,
        &[&[1], &1_100_000_000i32.to_le_bytes()[..]].concat(),
    );
    let entry = |path, month: u16, extra| ZipEntry {
        path,
        time: 23 << 11 | 59 << 5 | 29,
        date: 40 << 9 | month << 5 | 29,
        extra,
        ..ZipEntry::default()
    };
    let zip = Zip::new()
        .entry(entry(b"winter", 2, b""))
        .entry(entry(b"summer/", 7, b""))
        .entry(entry(b"unknown", 12, b""))
        .entry(entry(b"with a zone", 2, &extended))
        .entry(entry(b"no such month", 13, b""));
    let mut seen = Vec::new();
    let read = |time: LocalTime| {
        seen.push((
            (time.year(), time.month(), time.day()),
            (time.hour(), time.minute(), time.second()),
        ));
        match time.month() {
            2 => Some(time.as_utc() - Duration::from_secs(3_600)),
            7 => Some(time.as_utc() - Duration::from_secs(7_200)),
            _ => None,
        }
    };
    let temp = TempDir::new();
    let dest = temp.join("out");
    try_unpack_zip(&zip.finish(), &dest, options().read_local_times(read)).unwrap();
    let clock = (23, 59, 58);
    assert_eq!(
        seen,
        [2, 7, 12].map(|month| ((2020, month, 29), clock)).to_vec()
    );
    for (path, expected) in [
        ("winter", 1_583_020_798 - 3_600),
        ("summer", 1_596_067_198 - 7_200),
        ("unknown", 1_609_286_398),
        ("with a zone", 1_100_000_000),
    ] {
        assert_eq!(modified(&dest.join(path)), at(expected), "{path}");
    }
}

#[test]
fn an_ms_dos_time_that_does_not_exist_is_left_out() {
    let minute = Duration::from_secs(60);
    let now = std::time::SystemTime::now();
    let about_now = now - minute..now + minute;
    for (time, date) in [
        (0, 0),
        (0, 1 << 5),
        (0, 13 << 5 | 1),
        (24 << 11, 0x21),
        (60 << 5, 0x21),
        (30, 0x21),
        (0, 1 << 9 | 2 << 5 | 29),
        (0, 120 << 9 | 2 << 5 | 29),
    ] {
        let temp = TempDir::new();
        let zip = Zip::new().entry(ZipEntry {
            path: b"file",
            time,
            date,
            ..ZipEntry::default()
        });
        unpack(zip, &temp.join("out"));
        assert!(
            about_now.contains(&modified(&temp.join("out/file"))),
            "{time} {date}"
        );
    }
}

fn zip64_sizes(sizes: &[u64]) -> Vec<u8> {
    let sizes: Vec<u8> = sizes.iter().flat_map(|size| size.to_le_bytes()).collect();
    extra(0x0001, &sizes)
}

#[test]
fn a_zip64_archive_unpacks() {
    let temp = TempDir::new();
    let sizes = zip64_sizes(&[5, 5, 0]);
    let entry = |extra| ZipEntry {
        path: b"file",
        content: b"12345",
        stored_size: Some(u32::MAX),
        size: Some(u32::MAX),
        offset: Some(u32::MAX),
        extra,
        ..ZipEntry::default()
    };
    let zip = Zip::new().entry(entry(&sizes));
    let ends = [
        ("plain", zip.clone().finish()),
        ("zip64", zip.clone().finish_zip64(45, b"")),
        (
            "behind",
            [b"junk".to_vec(), zip.clone().finish_zip64(45, b"")].concat(),
        ),
    ];
    for (case, zip) in ends {
        try_unpack_zip(&zip, &temp.join(case), options()).expect(case);
        assert_eq!(fs::read(temp.join(case).join("file")).unwrap(), b"12345");
    }

    let wrong = zip64_sizes(&[5 + (1 << 32), 5, 0]);
    assert!(is_damaged(&Zip::new().entry(entry(&wrong)).finish()));
    let short = extra(0x0001, &[5, 0, 0, 0]);
    assert!(is_damaged(&Zip::new().entry(entry(&short)).finish()));
    let mut miscounted = zip.finish_zip64(45, b"");
    let count = miscounted.len() - 22 - 20 - 56 + 32;
    miscounted[count + 2] = 1;
    assert!(is_damaged(&miscounted));
}

#[test]
fn a_zip64_end_record_is_found_where_its_recorded_place_is_past_any_file() {
    let temp = TempDir::new();
    let mut zip = Zip::new().file("a", "x").finish_zip64(45, b"");
    let recorded = zip.len() - 22 - 20 + 8;
    zip[recorded..recorded + 8].fill(0xff);
    fs::write(temp.join("zip"), &zip).unwrap();
    let archive = fs::File::open(temp.join("zip")).unwrap();
    unpack_zip(archive, temp.join("out"), options()).unwrap();
    assert_eq!(list(&temp.join("out")), ["a"]);
}

#[test]
fn a_zip64_field_holds_only_the_numbers_that_do_not_fit_the_header() {
    let temp = TempDir::new();
    let [five, zero] = [5, 0].map(|number| zip64_sizes(&[number]));
    let entry = |path, extra| ZipEntry {
        path,
        content: b"12345",
        extra,
        ..ZipEntry::default()
    };
    let zip = Zip::new()
        .entry(ZipEntry {
            offset: Some(u32::MAX),
            ..entry(b"offset", &zero)
        })
        .entry(ZipEntry {
            size: Some(u32::MAX),
            ..entry(b"size", &five)
        })
        .entry(ZipEntry {
            stored_size: Some(u32::MAX),
            ..entry(b"stored", &five)
        })
        .entry(ZipEntry {
            content: b"\xcb\x48\xcd\xc9\xc9\x07\0",
            method: 8,
            checksum: Some(crc32(b"hello")),
            stored_size: Some(u32::MAX),
            size: Some(u32::MAX),
            ..entry(b"both", &zip64_sizes(&[5, 7]))
        });
    unpack(zip, &temp.join("out"));
    assert_eq!(
        list(&temp.join("out")),
        ["both", "offset", "size", "stored"]
    );
}

#[test]
fn a_zip_can_have_more_entries_than_its_plain_end_record_can_count() {
    let temp = TempDir::new();
    let unreadable = || ZipEntry {
        path: b"b",
        method: 14,
        ..ZipEntry::default()
    };
    let zip = (0..65_537).fold(Zip::new().file("a", ""), |zip, _| zip.entry(unreadable()));
    for (case, zip) in [
        ("zip64", zip.clone().finish_zip64(45, b"")),
        ("plain", zip.finish()),
    ] {
        let options = limited(1, 65_538).skip_unreadable_entries(true);
        let report = try_unpack_zip(&zip, &temp.join(case), options).expect(case);
        assert_eq!(report.skipped().len(), 65_537);
        assert_eq!(list(&temp.join(case)), ["a"]);
    }
}

#[test]
fn a_zip_behind_other_data_or_with_a_comment_unpacks() {
    let zip = Zip::new().file("a", "x").file("b", "y").finish();
    let program = b"a program that unpacks what follows it".to_vec();
    let start = program.len() as u32;
    let entry = |path, offset| ZipEntry {
        path,
        content: b"x",
        offset: Some(offset),
        ..ZipEntry::default()
    };
    let moved = Zip::new()
        .entry(entry(b"a", start))
        .entry(entry(b"b", start + 32));
    let mut corrected = [program.clone(), moved.finish()].concat();
    let end = corrected.len() - 6;
    corrected[end] += start as u8;
    let commented = |length: u16, comment: &[u8]| {
        let without = &zip[..zip.len() - 2];
        [without, &length.to_le_bytes(), comment].concat()
    };
    let longest = vec![b'c'; 0xffff];
    for (case, zip) in [
        (
            "offsets from its own start",
            [program, zip.clone()].concat(),
        ),
        ("offsets from the start of the file", corrected),
        (
            "a gap behind the directory",
            [&zip[..zip.len() - 22], b"gap", &zip[zip.len() - 22..]].concat(),
        ),
        ("a comment", commented(7, b"comment")),
        ("the longest comment", commented(0xffff, &longest)),
        (
            "the mark of an end in the comment",
            commented(26, b"PK\x05\x06 that is no end at all"),
        ),
        ("something behind it", [&zip[..], b"\n"].concat()),
    ] {
        let temp = TempDir::new();
        try_unpack_zip(&zip, &temp.join("out"), options()).expect(case);
        assert_eq!(list(&temp.join("out")), ["a", "b"], "{case}");
    }
}

#[test]
fn a_zip_is_read_from_its_start_wherever_the_reader_stands() {
    let temp = TempDir::new();
    let mut archive = Cursor::new(Zip::new().file("a", "x").finish());
    archive.seek(SeekFrom::Start(10)).unwrap();
    unpack_zip(archive, temp.join("out"), options()).unwrap();
    assert_eq!(list(&temp.join("out")), ["a"]);
}

#[test]
fn an_empty_zip_unpacks_to_an_empty_folder() {
    let temp = TempDir::new();
    unpack(Zip::new(), &temp.join("out"));
    assert_eq!(temp.list(), ["out/"]);
}

#[test]
fn a_zip_split_over_files_or_with_a_hidden_directory_is_unsupported() {
    let zip = Zip::new().file("a", "x");
    for byte in [4, 6] {
        let mut split = zip.clone().finish();
        let end = split.len() - 22;
        split[end + byte] = 1;
        assert!(!is_damaged(&split), "byte {byte}");
    }
    assert!(!is_damaged(&zip.clone().finish_zip64(62, &[1; 28])));
    let temp = TempDir::new();
    for (version, extension) in [(62, &[][..]), (45, &[1; 28])] {
        let plain = zip.clone().finish_zip64(version, extension);
        let dest = temp.join(&version.to_string());
        try_unpack_zip(&plain, &dest, options()).unwrap();
    }
}

#[test]
fn a_zip_cut_short_anywhere_is_damaged() {
    let zip = Zip::new().file("a", "content").file("b", "more").finish();
    for length in 0..zip.len() {
        assert!(is_damaged(&zip[..length]), "{length}");
    }
    assert!(is_damaged(&[7; 70_000]));
}

#[test]
fn a_directory_that_does_not_fit_the_archive_is_damaged() {
    let zip = Zip::new().file("a", "content").file("b", "more").finish();
    let end = zip.len() - 22;
    let directory = end - 2 * 47;
    let change = |at: usize, value: u8| {
        let mut zip = zip.clone();
        assert_ne!(zip[at], value);
        zip[at] = value;
        zip
    };
    for (case, zip) in [
        ("more entries than there are", change(end + 10, 3)),
        ("fewer entries than there are", change(end + 10, 1)),
        ("no entry where the first should be", change(directory, 0)),
        ("a directory larger than the archive", change(end + 14, 1)),
        (
            "a name longer than the archive",
            change(directory + 47 + 29, 0xff),
        ),
        ("a header past the end", change(directory + 47 + 44, 1)),
        ("content past the end", change(directory + 47 + 21, 1)),
    ] {
        assert!(is_damaged(&zip), "{case}");
    }
    for (attributes, flags) in [(SYMBOLIC_LINK, 0), (0, 1)] {
        let zip = Zip::new().file("good", "").entry(ZipEntry {
            path: b"cut short",
            host: UNIX,
            attributes,
            flags,
            stored_size: Some(1_000),
            ..ZipEntry::default()
        });
        assert!(is_damaged(&zip.finish()));
    }
}

fn fails_while_writing(zip: &[u8]) -> bool {
    let temp = TempDir::new();
    let keep = options().keep_completed_files(true);
    let result = try_unpack_zip(zip, &temp.join("kept"), keep);
    let damaged = matches!(result, Err(Error::Damaged { .. }));
    assert_eq!(list(&temp.join("kept")), ["good"], "{result:?}");
    fs::remove_dir_all(temp.join("kept")).unwrap();
    assert!(try_unpack_zip(zip, &temp.join("out"), options()).is_err());
    assert!(temp.list().is_empty());
    damaged
}

#[test]
fn an_entry_that_does_not_match_its_record_is_damaged() {
    let entry = || ZipEntry {
        path: b"bad",
        content: b"content",
        ..ZipEntry::default()
    };
    let hello = b"\xcb\x48\xcd\xc9\xc9\x07\0";
    let deflated = |content| ZipEntry {
        content,
        method: 8,
        size: Some(5),
        checksum: Some(crc32(b"hello")),
        ..entry()
    };
    for (case, bad) in [
        (
            "checksum",
            ZipEntry {
                checksum: Some(1),
                ..entry()
            },
        ),
        (
            "size",
            ZipEntry {
                size: Some(6),
                ..entry()
            },
        ),
        (
            "local header",
            ZipEntry {
                offset: Some(1),
                ..entry()
            },
        ),
        ("cut short", deflated(&hello[..5])),
        ("no such block", deflated(b"\x07")),
    ] {
        let zip = Zip::new().file("good", "x").entry(bad).finish();
        assert!(fails_while_writing(&zip), "{case}");
    }
    let temp = TempDir::new();
    let good = [&hello[..], b"and more"].concat();
    unpack(Zip::new().entry(deflated(&good)), &temp.join("out"));
    assert_eq!(fs::read(temp.join("out/bad")).unwrap(), b"hello");
}

#[test]
fn an_empty_file_needs_no_compressed_data() {
    let empty = |path, method, size| ZipEntry {
        path,
        method,
        size: Some(size),
        ..ZipEntry::default()
    };
    let temp = TempDir::new();
    let zip = Zip::new()
        .entry(empty(b"deflate", 8, 0))
        .entry(empty(b"deflate64", 9, 0));
    unpack(zip, &temp.join("out"));
    assert_eq!(list(&temp.join("out")), ["deflate", "deflate64"]);
    assert!(is_damaged(&Zip::new().entry(empty(b"file", 8, 5)).finish()));
}

#[test]
fn a_zip_is_read_no_further_than_the_app_allows() {
    let zip = Zip::new()
        .file("./", "")
        .file("a", "")
        .file("b", "")
        .file("bad/", "a folder with content")
        .finish();
    let too_long = Zip::new()
        .entry(ZipEntry {
            path: &[0xff; 4_097],
            ..ZipEntry::default()
        })
        .finish();
    let top_folders = (0..3).fold(Zip::new(), |zip, _| zip.file("./", ""));
    let temp = TempDir::new();
    let dest = temp.join("out");
    let is_limited = |zip: &[u8], files| {
        let result = try_unpack_zip(zip, &dest, limited(100, files));
        matches!(
            result,
            Err(Error::LimitReached {
                limit: Limit::Files,
                ..
            })
        )
    };
    assert!(is_limited(&zip, 1));
    assert!(!is_limited(&zip, 2));
    assert!(is_limited(&top_folders.clone().finish(), 1));
    let options = options().decode_names(|_| panic!("the name is too long"));
    let result = try_unpack_zip(&too_long, &dest, options);
    assert!(matches!(result, Err(Error::Unsupported { .. })));
    assert!(temp.list().is_empty());
    try_unpack_zip(&top_folders.finish(), &dest, limited(100, 2)).unwrap();
}

#[test]
fn a_zip_cannot_unpack_to_more_than_the_app_allows() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let kernel = content(1_000);
    let overlapping = (0..100).fold(Zip::new().file("0", &kernel), |zip, i| {
        zip.entry(ZipEntry {
            path: format!("{}", i + 1).as_bytes(),
            stored_size: Some(1_000),
            size: Some(1_000),
            checksum: Some(crc32(kernel.as_bytes())),
            offset: Some(0),
            ..ZipEntry::default()
        })
    });
    let zip = overlapping.finish();
    assert!(zip.len() < 20_000);
    let result = try_unpack_zip(&zip, &dest, limited(100_999, 1_000));
    let bytes = Limit::Bytes;
    assert!(
        matches!(result, Err(Error::LimitReached { limit, .. }) if limit == bytes),
        "{result:?}"
    );
    assert!(temp.list().is_empty());
    try_unpack_zip(&zip, &dest, limited(101_000, 1_000)).unwrap();
    fs::remove_dir_all(&dest).unwrap();

    let keep = limited(1_000_000, 100).keep_completed_files(true);
    let result = try_unpack_zip(&zip, &dest, keep);
    let files = Limit::Files;
    assert!(
        matches!(result, Err(Error::LimitReached { limit, .. }) if limit == files),
        "{result:?}"
    );
    assert!(temp.list().is_empty());
    try_unpack_zip(&zip, &dest, limited(1_000_000, 101)).unwrap();
}

#[test]
fn a_size_a_zip_only_declares_does_not_count() {
    let temp = TempDir::new();
    let zip = Zip::new().entry(ZipEntry {
        path: b"file",
        content: b"12345",
        size: Some(1_000_000),
        ..ZipEntry::default()
    });
    let result = try_unpack_zip(&zip.finish(), &temp.join("out"), limited(10, 1));
    assert!(matches!(result, Err(Error::Damaged { .. })), "{result:?}");
}

#[test]
fn progress_on_a_zip_never_passes_its_length() {
    let temp = TempDir::new();
    let zip = Zip::new()
        .file("a", &content(1_000_000))
        .file("b", &content(1_000_000));
    let zip = (0..100)
        .fold(zip, |zip, i| zip.file(&i.to_string(), ""))
        .finish();
    let mut seen = Vec::new();
    let report = |read| {
        seen.push(read);
        ControlFlow::Continue(())
    };
    try_unpack_zip(&zip, &temp.join("out"), options().on_progress(report)).unwrap();
    assert!(seen.is_sorted() && seen.len() > 130, "{}", seen.len());
    assert_eq!(*seen.last().unwrap(), zip.len() as u64);
    seen.dedup();
    assert!(seen.len() > 20, "{seen:?}");
}

#[test]
fn nothing_is_left_of_a_zip_after_a_stop() {
    let temp = TempDir::new();
    let zip = Zip::new()
        .file("a", &content(300_000))
        .symlink("link", "a")
        .file("b/c", &content(300_000))
        .finish();
    let mut stopped = 0;
    for calls in 0.. {
        let options = options().on_progress(stop_after(calls));
        match try_unpack_zip(&zip, &temp.join("out"), options) {
            Err(Error::Stopped) => stopped += 1,
            Ok(_) => break,
            other => panic!("{other:?}"),
        }
        assert!(temp.list().is_empty(), "after {calls}");
    }
    assert!(stopped > 10, "{stopped}");
}

#[test]
fn a_destination_that_exists_is_left_as_it_is_by_a_zip() {
    let temp = TempDir::new();
    fs::create_dir(temp.join("out")).unwrap();
    fs::write(temp.join("out/plain.txt"), "mine").unwrap();
    let result = unpack_zip(fixture("python.zip"), temp.join("out"), options());
    assert!(matches!(result, Err(Error::DestinationExists { .. })));
    assert_eq!(temp.list(), ["out/", "out/plain.txt"]);
    assert_eq!(fs::read(temp.join("out/plain.txt")).unwrap(), b"mine");
}
