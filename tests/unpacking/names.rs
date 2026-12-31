use std::fs;
use std::path::Path;

use justzip::{Error, Options, RenameReason, SkipReason, unpack_tar, unpack_tar_gz};

use crate::common::{
    Entry, KOREAN, Tar, TempDir, at, check_tree, cp949, fixture, ignores_case, list, modified,
    options, renamed, skipped, unpack,
};

#[test]
fn names_windows_cannot_store_are_changed_there_and_kept_elsewhere() {
    use RenameReason::{Character, Reserved, TrailingDotOrSpace};
    for (name, changed, reason) in [
        ("a:b.txt", "a_b.txt", Character),
        ("what?*.txt", "what__.txt", Character),
        ("<\"|>", "____", Character),
        ("back\\slash", "back_slash", Character),
        ("tab\t.txt", "tab_.txt", Character),
        ("CON.txt", "_CON.txt", Reserved),
        ("nul", "_nul", Reserved),
        ("Aux.tar.gz", "_Aux.tar.gz", Reserved),
        ("com1", "_com1", Reserved),
        ("LPT\u{b2}.x", "_LPT\u{b2}.x", Reserved),
        ("prn .txt", "_prn .txt", Reserved),
        ("conout$", "_conout$", Reserved),
        ("dot.", "dot_", TrailingDotOrSpace),
        ("space ", "space_", TrailingDotOrSpace),
        ("many. .", "many. _", TrailingDotOrSpace),
        ("con/file", "_con/file", Reserved),
    ] {
        let temp = TempDir::new();
        let dest = temp.join("out");
        let report = unpack(Tar::new().file(name, "content"), &dest);
        let expected = if cfg!(windows) { changed } else { name };
        assert_eq!(list(&dest).last().unwrap(), expected, "{name}");
        if cfg!(windows) {
            assert_eq!(renamed(&report), [(name.into(), changed.into(), reason)]);
        } else {
            assert!(report.renamed().is_empty(), "{name}");
        }
    }
}

#[test]
fn only_what_is_there_at_the_end_is_reported_as_renamed() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let tar = Tar::new()
        .file("twice:", "old")
        .file("twice:", "new")
        .file("deep/er/file", "x")
        .symlink("way", "deep/er")
        .symlink("link:", "way/..")
        .symlink("way", ".");
    let report = unpack(tar, &dest);
    assert_eq!(
        skipped(&report),
        [("link:".into(), SkipReason::LinkOutside)]
    );
    if cfg!(windows) {
        let character = RenameReason::Character;
        assert_eq!(
            renamed(&report),
            [("twice:".into(), "twice_".into(), character)]
        );
    }
}

#[test]
fn names_that_only_resemble_device_names_are_kept() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let names = ["COM10.txt", "CONsole", "LPT", "com0", "nu.l", "x.con"];
    let tar = names
        .iter()
        .fold(Tar::new(), |tar, name| tar.file(name, ""));
    let report = unpack(tar, &dest);
    assert!(report.renamed().is_empty(), "{report:?}");
    assert_eq!(list(&dest), names);
}

#[test]
fn links_follow_the_names_that_were_changed() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let tar = Tar::new()
        .file("a:b/file.", "content")
        .hard_link("hard", "a:b/file.")
        .symlink("soft", "a:b/file.");
    let report = unpack(tar, &dest);
    assert!(report.skipped().is_empty(), "{report:?}");
    assert_eq!(fs::read(dest.join("hard")).unwrap(), b"content");
    assert_eq!(fs::read(dest.join("soft")).unwrap(), b"content");
}

#[test]
fn a_name_that_is_not_utf_8_is_kept_where_the_system_can_store_it() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let report = unpack_tar_gz(fixture("bsdtar-ustar.tar.gz"), &dest, options()).unwrap();
    let name = b"tree/\xc7\xd1\xb1\xdb.txt";
    if cfg!(any(windows, target_vendor = "apple")) {
        let [renamed] = report.renamed() else {
            panic!("{report:?}")
        };
        assert_eq!(renamed.name().as_bytes(), name);
        assert_eq!(renamed.reason(), RenameReason::NotUtf8);
        assert_eq!(fs::read(dest.join(renamed.path())).unwrap(), b"korean\n");
    } else {
        assert!(report.renamed().is_empty(), "{report:?}");
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let path = dest.join(std::ffi::OsStr::from_bytes(name));
            assert_eq!(fs::read(path).unwrap(), b"korean\n");
        }
    }
}

#[test]
fn the_apps_decoder_reads_tar_names_that_are_not_utf_8() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let mut seen = Vec::new();
    let options = options().decode_names(|name| {
        seen.push(name.to_vec());
        cp949(name)
    });
    let report = unpack_tar_gz(fixture("bsdtar-ustar.tar.gz"), &dest, options).unwrap();
    assert!(report.renamed().is_empty(), "{report:?}");
    check_tree(&dest, "한글.txt");
    assert_eq!(seen, [[b"tree/", KOREAN, b".txt"].concat()]);
}

#[test]
fn links_in_a_tar_follow_the_names_the_app_decoded() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let entry = |kind, path, target| Entry {
        kind,
        path,
        target,
        ..Entry::default()
    };
    let tar = Tar::new()
        .entry(Entry {
            content: b"x",
            ..entry(b'0', KOREAN, b"")
        })
        .entry(entry(b'1', b"hard", KOREAN))
        .entry(entry(b'2', b"soft", KOREAN))
        .finish();
    let report = unpack_tar(&tar[..], &dest, options().decode_names(cp949)).unwrap();
    assert!(report.skipped().is_empty(), "{report:?}");
    assert_eq!(list(&dest), ["hard", "soft", "한글"]);
    assert_eq!(fs::read(dest.join("soft")).unwrap(), b"x");
}

#[test]
fn a_tar_name_the_app_cannot_decode_is_handled_as_without_a_decoder() {
    let unpacked = |options: Options<'_>| {
        let temp = TempDir::new();
        let dest = temp.join("out");
        unpack_tar_gz(fixture("bsdtar-ustar.tar.gz"), &dest, options).unwrap();
        list(&dest)
    };
    let without = unpacked(options());
    assert_eq!(unpacked(options().decode_names(|_| None)), without);
}

#[test]
fn a_decoded_name_that_leaves_the_destination_fails_the_run() {
    let temp = TempDir::new();
    let tar = Tar::new().entry(Entry {
        path: b"\xff",
        ..Entry::default()
    });
    let options = options().decode_names(|_| Some("../evil".into()));
    let result = unpack_tar(&tar.finish()[..], temp.join("out"), options);
    assert!(
        matches!(result, Err(Error::UnsafePath { .. })),
        "{result:?}"
    );
    assert!(temp.list().is_empty());
}

#[test]
fn of_two_entries_with_one_name_the_later_remains() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let tar = Tar::new()
        .file("file", "old and longer")
        .hard_link("other", "file")
        .file("./file", "new")
        .file("target", "target")
        .symlink("link", "target")
        .file("link", "no link")
        .file("to-link", "file")
        .symlink("to-link", "target")
        .folder("folder")
        .file("folder", "no folder")
        .file("to-folder", "file")
        .folder("to-folder")
        .file("to-folder/inside", "x")
        .hard_link("again", "target")
        .hard_link("again", "target")
        .hard_link("target", "target");
    let report = unpack(tar, &dest);
    assert!(report.skipped().is_empty(), "{report:?}");
    let read = |name: &str| fs::read_to_string(dest.join(name)).unwrap();
    assert_eq!(read("file"), "new");
    assert_eq!(read("other"), "old and longer");
    assert_eq!(read("target"), "target");
    assert_eq!(read("link"), "no link");
    assert_eq!(
        fs::read_link(dest.join("to-link")).unwrap(),
        Path::new("target")
    );
    assert_eq!(read("folder"), "no folder");
    assert_eq!(read("again"), "target");
    assert_eq!(
        list(&dest),
        [
            "again",
            "file",
            "folder",
            "link",
            "other",
            "target",
            "to-folder/",
            "to-folder/inside",
            "to-link"
        ]
    );
}

fn lossy(name: &[u8]) -> Option<String> {
    Some(String::from_utf8_lossy(name).into_owned())
}

#[test]
fn of_two_names_the_decoder_makes_one_the_first_is_kept() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let file = |path, content| Entry {
        path,
        content,
        ..Entry::default()
    };
    let other = |kind, path, target| Entry {
        kind,
        path,
        target,
        ..Entry::default()
    };
    let tar = Tar::new()
        .entry(file(b"\xfe", b"first"))
        .entry(file(b"\xff", b"second"))
        .entry(file("\u{fffd}".as_bytes(), b"third"))
        .entry(other(b'1', b"\xfd", b"\xfe"))
        .entry(other(b'2', b"\xfc", b"\xfe"))
        .entry(file(b"./\xfe", b"the later of one name"))
        .entry(other(b'5', b"folder\xfe/", b""))
        .entry(other(b'5', b"folder\xff/", b""))
        .entry(file(b"folder\xff/file", b"x"))
        .finish();
    let report = unpack_tar(&tar[..], &dest, options().decode_names(lossy)).unwrap();
    let taken = ("\u{fffd}".to_string(), SkipReason::NameTaken);
    assert_eq!(skipped(&report), vec![taken; 4]);
    let kept = fs::read_to_string(dest.join("\u{fffd}")).unwrap();
    assert_eq!(kept, "the later of one name");
    let folder = "folder\u{fffd}/";
    let expected = [folder.into(), format!("{folder}file"), "\u{fffd}".into()];
    assert_eq!(list(&dest), expected);
}

#[test]
fn a_hard_link_never_gets_the_content_of_the_file_that_was_kept_instead() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let ignores_case = ignores_case(&temp);
    let entry = |kind, path, target, content| Entry {
        kind,
        path,
        target,
        content,
        ..Entry::default()
    };
    let tar = Tar::new()
        .entry(entry(b'0', b"\xfe", b"", b"first"))
        .entry(entry(b'0', b"\xff", b"", b"second"))
        .entry(entry(b'1', b"to the first", b"\xfe", b""))
        .entry(entry(b'1', b"to the second", b"./\xff", b""))
        .entry(entry(b'1', b"by its text", "\u{fffd}".as_bytes(), b""))
        .file("A", "upper")
        .file("a", "lower")
        .hard_link("to a", "a")
        .finish();
    let report = unpack_tar(&tar[..], &dest, options().decode_names(lossy)).unwrap();
    let (taken, missing) = (SkipReason::NameTaken, SkipReason::LinkTargetMissing);
    let mut expected = vec![
        ("\u{fffd}".to_string(), taken),
        ("to the second".into(), missing),
    ];
    if ignores_case {
        expected.extend([("a".into(), taken), ("to a".into(), missing)]);
    } else {
        assert_eq!(fs::read(dest.join("to a")).unwrap(), b"lower");
    }
    assert_eq!(skipped(&report), expected);
    for link in ["to the first", "by its text"] {
        assert_eq!(fs::read(dest.join(link)).unwrap(), b"first", "{link}");
    }
}

#[test]
fn a_stored_path_no_system_can_store_is_refused_however_short_it_decodes() {
    let temp = TempDir::new();
    let long = "\u{e9}".repeat(4_097);
    let latin_1 = long.chars().map(|char| char as u8).collect::<Vec<_>>();
    let entry = Entry {
        kind: b'L',
        path: b"long",
        content: &latin_1,
        ..Entry::default()
    };
    let tar = Tar::new().entry(entry).file("", "").finish();
    let options = options().decode_names(|_| Some("short".into()));
    let result = unpack_tar(&tar[..], temp.join("out"), options);
    assert!(
        matches!(result, Err(Error::Unsupported { .. })),
        "{result:?}"
    );
}

#[test]
fn an_entry_that_is_skipped_does_not_take_the_place_of_an_earlier_one() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let tar = Tar::new()
        .file("file", "kept")
        .symlink("file", "../outside")
        .hard_link("file", "nothing")
        .symlink("file", "");
    let report = unpack(tar, &dest);
    assert_eq!(report.skipped().len(), 3);
    assert_eq!(fs::read(dest.join("file")).unwrap(), b"kept");
    assert_eq!(list(&dest), ["file"]);
}

#[test]
fn a_folder_that_holds_something_is_not_replaced() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let tar = Tar::new()
        .folder("folder")
        .file("folder/file", "x")
        .file("folder", "y");
    assert_eq!(
        skipped(&unpack(tar, &dest)),
        [("folder".into(), SkipReason::NameTaken)]
    );
    assert_eq!(list(&dest), ["folder/", "folder/file"]);
}

#[test]
fn an_entry_that_replaces_a_folder_keeps_its_own_time() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let entry = Entry {
        path: b"entry",
        time: 1_200_000_000,
        ..Entry::default()
    };
    unpack(Tar::new().folder("entry").entry(entry), &dest);
    assert_eq!(modified(&dest.join("entry")), at(1_200_000_000));
}

#[test]
fn of_two_names_the_file_system_takes_for_one_the_first_is_kept() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let ignores_case = ignores_case(&temp);
    let tar = Tar::new()
        .file("A.txt", "first")
        .file("a.txt", "second")
        .symlink("a.TXT", "A.txt")
        .file("Folder/one", "one")
        .file("folder/two", "two")
        .file("folder/ONE", "other")
        .file("folder", "file");
    let report = unpack(tar, &dest);
    assert_eq!(fs::read(dest.join("A.txt")).unwrap(), b"first");
    assert_eq!(fs::read(dest.join("Folder/one")).unwrap(), b"one");
    assert_eq!(fs::read(dest.join("folder/two")).unwrap(), b"two");
    let taken = |name: &str| (name.to_string(), SkipReason::NameTaken);
    if ignores_case {
        let expected = ["a.txt", "a.TXT", "folder/ONE", "folder"].map(taken);
        assert_eq!(skipped(&report), expected);
    } else {
        assert_eq!(skipped(&report), [taken("folder")]);
        assert_eq!(fs::read(dest.join("a.txt")).unwrap(), b"second");
    }
}

#[test]
fn a_changed_name_does_not_replace_the_entry_that_has_it() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let report = unpack(Tar::new().file("a_b", "first").file("a:b", "second"), &dest);
    assert_eq!(fs::read(dest.join("a_b")).unwrap(), b"first");
    if cfg!(windows) {
        assert_eq!(skipped(&report), [("a:b".into(), SkipReason::NameTaken)]);
        assert!(report.renamed().is_empty());
    } else {
        assert!(report.skipped().is_empty());
    }
}

#[test]
fn an_entry_below_a_file_is_skipped() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let tar = Tar::new()
        .file("file", "content")
        .file("file/below", "x")
        .folder("file/a/b");
    let report = unpack(tar, &dest);
    let taken = SkipReason::NameTaken;
    assert_eq!(
        skipped(&report),
        [("file/below".into(), taken), ("file/a/b".into(), taken)]
    );
    assert_eq!(fs::read(dest.join("file")).unwrap(), b"content");
}

#[test]
fn an_entry_for_the_top_folder_is_not_a_file() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let report = unpack(Tar::new().folder("./").file("a", "x"), &dest);
    assert!(report.skipped().is_empty() && report.renamed().is_empty());
    assert_eq!(list(&dest), ["a"]);
    let entry = Entry {
        path: b"./",
        content: b"x",
        ..Entry::default()
    };
    let result = crate::common::try_unpack(Tar::new().entry(entry), &temp.join("other"));
    assert!(matches!(result, Err(Error::Damaged { .. })), "{result:?}");
}
