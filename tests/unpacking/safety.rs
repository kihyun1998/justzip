use std::fs;

use justzip::{Error, Limit, Limits, Options, SkipReason, unpack_gz, unpack_tar, unpack_tar_gz};

use crate::common::{Entry, Tar, TempDir, fixture, list, options, skipped, try_unpack, unpack};

const PATHS_THAT_LEAVE: &[&str] = &[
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

#[test]
fn a_path_that_leaves_the_destination_fails_the_run() {
    for path in PATHS_THAT_LEAVE {
        for kind in [b'0', b'1', b'2', b'3', b'5'] {
            let temp = TempDir::new();
            fs::create_dir(temp.join("around")).unwrap();
            let entry = Entry {
                kind,
                path: path.as_bytes(),
                target: b"good",
                ..Entry::default()
            };
            let tar = Tar::new().file("good", "good").entry(entry);
            match try_unpack(tar, &temp.join("around/out")) {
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
fn a_path_that_goes_up_and_stays_inside_unpacks() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    unpack(Tar::new().file("./a/.././b//c.txt", "c"), &dest);
    assert_eq!(list(&dest), ["b/", "b/c.txt"]);
}

#[test]
fn a_link_that_points_outside_is_skipped_and_the_rest_unpacks() {
    for target in [
        "../secret",
        "..",
        "sub/../../secret",
        "/etc/hosts",
        "C:\\Windows\\win.ini",
        "\\\\server\\share\\file",
        #[cfg(windows)]
        "..\\secret",
        #[cfg(windows)]
        "\\Windows",
    ] {
        for kind in [b'1', b'2'] {
            let temp = TempDir::new();
            fs::write(temp.join("secret"), "secret").unwrap();
            let dest = temp.join("out");
            let target = target.as_bytes();
            let entry = Entry {
                kind,
                path: b"link",
                target,
                ..Entry::default()
            };
            let report = unpack(
                Tar::new().folder("sub").entry(entry).file("after", "x"),
                &dest,
            );
            assert_eq!(skipped(&report), [("link".into(), SkipReason::LinkOutside)]);
            assert_eq!(list(&dest), ["after", "sub/"]);
            assert_eq!(fs::read(temp.join("secret")).unwrap(), b"secret");
        }
    }
}

#[test]
fn a_link_that_points_outside_through_other_links_is_skipped() {
    let base = || {
        Tar::new()
            .folder("deep")
            .folder("deep/er")
            .file("deep/er/file", "x")
    };
    for (case, tar, out) in [
        (
            "through a link to the top",
            base().symlink("top", ".").symlink("out", "top/.."),
            "out",
        ),
        (
            "through links that together go up too far",
            base()
                .symlink("deep/er/up", "..")
                .symlink("out", "deep/er/up/../.."),
            "out",
        ),
        (
            "a hard link moves a symbolic link up",
            base()
                .symlink("deep/link", "../deep")
                .hard_link("out", "deep/link"),
            "out",
        ),
        (
            "a folder replaces the link another one goes through",
            base()
                .symlink("way", "deep/er")
                .symlink("out", "way/../..")
                .folder("way"),
            "out",
        ),
        (
            "a link replaces the folder another one goes through",
            base()
                .folder("way/x/y")
                .symlink("out", "way/x/y/../../..")
                .folder("a")
                .symlink("deep/up", "..")
                .symlink("last", "deep/up/deep/up/.."),
            "last",
        ),
        (
            "a loop",
            base().symlink("out", "back").symlink("back", "out"),
            "out",
        ),
    ] {
        let temp = TempDir::new();
        fs::write(temp.join("secret"), "secret").unwrap();
        let dest = temp.join("out");
        let report = unpack(tar, &dest);
        let skipped = skipped(&report);
        assert!(
            skipped.contains(&(out.into(), SkipReason::LinkOutside)),
            "{case}: {skipped:?}"
        );
        assert!(fs::symlink_metadata(dest.join(out)).is_err(), "{case}");
        assert_eq!(fs::read(dest.join("deep/er/file")).unwrap(), b"x", "{case}");
    }
}

#[test]
fn a_link_to_a_link_that_was_skipped_is_skipped() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let tar = Tar::new()
        .symlink("first", "second")
        .symlink("second", "../secret")
        .file("f", "x");
    let mut skipped = skipped(&unpack(tar, &dest));
    skipped.sort_by(|a, b| a.0.cmp(&b.0));
    let outside = SkipReason::LinkOutside;
    assert_eq!(
        skipped,
        [("first".into(), outside), ("second".into(), outside)]
    );
    assert_eq!(list(&dest), ["f"]);
}

#[test]
fn nothing_is_written_through_a_link_that_points_outside() {
    let temp = TempDir::new();
    fs::create_dir(temp.join("victim")).unwrap();
    let dest = temp.join("out");
    let tar = Tar::new()
        .symlink("link", "../victim")
        .file("link/sub/file", "x");
    unpack(tar, &dest);
    assert_eq!(
        temp.list(),
        [
            "out/",
            "out/link/",
            "out/link/sub/",
            "out/link/sub/file",
            "victim/"
        ]
    );
}

#[test]
fn an_entry_below_a_link_that_came_to_point_outside_is_not_written_there() {
    let temp = TempDir::new();
    let tar = Tar::new()
        .folder("deep/er")
        .symlink("way", "deep/er")
        .symlink("out", "way/../..")
        .folder("way")
        .file("out/evil", "x");
    let result = try_unpack(tar, &temp.join("dest"));
    if cfg!(windows) {
        let report = result.unwrap();
        assert_eq!(skipped(&report), [("out".into(), SkipReason::LinkOutside)]);
        assert_eq!(fs::read(temp.join("dest/out/evil")).unwrap(), b"x");
    } else {
        match result {
            Err(Error::UnsafePath { name, .. }) => assert_eq!(name.as_bytes(), b"out/evil"),
            other => panic!("{other:?}"),
        }
        assert!(temp.list().is_empty());
    }
}

#[test]
fn a_link_is_judged_by_where_the_system_would_go() {
    let temp = TempDir::new();
    fs::write(temp.join("secret"), "secret").unwrap();
    let dest = temp.join("out");
    let tar = Tar::new()
        .file("deep/er/file", "x")
        .symlink("way", "deep/er")
        .symlink("link", "way/../../secret")
        .file("secret", "inside");
    let report = unpack(tar, &dest);
    if cfg!(windows) {
        assert_eq!(skipped(&report), [("link".into(), SkipReason::LinkOutside)]);
    } else {
        assert!(report.skipped().is_empty(), "{report:?}");
        assert_eq!(fs::read(dest.join("link")).unwrap(), b"inside");
    }
}

#[test]
fn entries_below_a_link_that_stays_inside_go_where_it_points() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let tar = Tar::new()
        .folder("usr/lib")
        .symlink("lib", "usr/lib")
        .file("lib/x/file", "x")
        .symlink("usr/lib/dangling", "../../later")
        .file("later", "late");
    let report = unpack(tar, &dest);
    assert!(report.skipped().is_empty(), "{report:?}");
    assert_eq!(
        list(&dest),
        [
            "later",
            "lib",
            "usr/",
            "usr/lib/",
            "usr/lib/dangling",
            "usr/lib/x/",
            "usr/lib/x/file"
        ]
    );
    assert_eq!(fs::read(dest.join("lib/x/file")).unwrap(), b"x");
    assert_eq!(fs::read(dest.join("lib/dangling")).unwrap(), b"late");
}

#[test]
fn a_link_to_a_folder_that_comes_later_opens_as_a_folder() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let tar = Tar::new()
        .symlink("chain", "sub/link")
        .symlink("sub/link", "../folder")
        .file("folder/file", "x");
    unpack(tar, &dest);
    for link in ["chain", "sub/link"] {
        assert_eq!(
            fs::read(dest.join(link).join("file")).unwrap(),
            b"x",
            "{link}"
        );
        assert_eq!(fs::read_dir(dest.join(link)).unwrap().count(), 1, "{link}");
    }
}

#[test]
fn a_link_the_system_refuses_or_whose_target_is_missing_is_skipped() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let tar = Tar::new()
        .folder("folder")
        .hard_link("to-folder", "folder")
        .hard_link("to-nothing", "nothing")
        .symlink("empty", "")
        .pax(b'x', &[("linkpath", &"n".repeat(70_000))])
        .symlink("too-long", "")
        .file("after", "x");
    assert_eq!(
        skipped(&unpack(tar, &dest)),
        [
            ("to-folder".into(), SkipReason::LinkRefused),
            ("to-nothing".into(), SkipReason::LinkTargetMissing),
            ("empty".into(), SkipReason::LinkRefused),
            ("too-long".into(), SkipReason::LinkRefused),
        ]
    );
    assert_eq!(list(&dest), ["after", "folder/"]);
}

#[test]
fn devices_and_other_special_entries_are_skipped() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let mut tar = Tar::new();
    for (kind, content) in [
        (b'3', &b""[..]),
        (b'4', b""),
        (b'6', b""),
        (b'M', &[1; 700]),
        (b'A', &[1; 700]),
    ] {
        tar = tar.entry(Entry {
            kind,
            path: &[kind],
            content,
            ..Entry::default()
        });
    }
    let report = unpack(tar.file("after", "x"), &dest);
    let special = SkipReason::Special;
    let expected = ["3", "4", "6", "M", "A"].map(|name| (name.to_string(), special));
    assert_eq!(skipped(&report), expected);
    assert_eq!(list(&dest), ["after"]);
}

#[test]
fn names_no_system_can_store_are_not_kept_in_memory() {
    let temp = TempDir::new();
    let longest = "n/".repeat(2_047) + "xy";
    for (path, unsupported) in [(longest.clone(), false), (longest + "z", true)] {
        let device = Entry {
            kind: b'3',
            ..Entry::default()
        };
        let tar = Tar::new().pax(b'g', &[("path", &path)]).entry(device);
        match try_unpack(tar, &temp.join("out")) {
            Err(Error::Unsupported { .. }) if unsupported => {}
            Ok(report) if !unsupported => {
                assert_eq!(skipped(&report), [(path, SkipReason::Special)]);
                fs::remove_dir_all(temp.join("out")).unwrap();
            }
            other => panic!("{} bytes: {other:?}", path.len()),
        }
    }
}

#[test]
fn a_link_target_no_system_can_store_is_skipped_without_following_it() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let inside = "a/../".repeat(900) + "file";
    let outside = "../".repeat(1_500);
    let tar = Tar::new()
        .folder("a")
        .file("file", "x")
        .pax(b'x', &[("linkpath", &inside)])
        .symlink("inside", "")
        .pax(b'x', &[("linkpath", &outside)])
        .symlink("soft", "")
        .pax(b'x', &[("linkpath", &outside)])
        .hard_link("hard", "");
    let refused = |name: &str| (name.to_string(), SkipReason::LinkRefused);
    assert_eq!(
        skipped(&unpack(tar, &dest)),
        ["inside", "soft", "hard"].map(refused)
    );
}

#[cfg(unix)]
#[test]
fn a_symbolic_link_keeps_its_text() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let targets = ["./file", "folder/", "folder//..//./file", "."];
    let mut tar = Tar::new().file("file", "x").folder("folder");
    for (i, target) in targets.iter().enumerate() {
        tar = tar
            .symlink(&i.to_string(), target)
            .hard_link(&format!("hard-{i}"), &i.to_string());
    }
    assert!(unpack(tar, &dest).skipped().is_empty());
    for (i, target) in targets.iter().enumerate() {
        for name in [i.to_string(), format!("hard-{i}")] {
            let link = fs::read_link(dest.join(name)).unwrap();
            assert_eq!(link.as_os_str(), *target);
        }
    }
}

#[cfg(unix)]
mod permissions {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::Path;

    use super::*;

    fn mode(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[test]
    fn setuid_setgid_and_sticky_are_not_restored() {
        let temp = TempDir::new();
        let dest = temp.join("out");
        let mut tar = Tar::new();
        for (path, kind) in [("file", b'0'), ("folder", b'5')] {
            tar = tar.entry(Entry {
                kind,
                path: path.as_bytes(),
                mode: 0o7755,
                ..Entry::default()
            });
        }
        unpack(tar, &dest);
        for path in ["file", "folder"] {
            let mode = mode(&dest.join(path));
            assert_eq!((mode & 0o7000, mode & 0o100), (0, 0o100), "{path} {mode:o}");
        }
    }

    #[test]
    fn nothing_becomes_more_open_than_the_archive_has_it() {
        let temp = TempDir::new();
        let dest = temp.join("out");
        let entry = |kind, path: &'static str, mode| Entry {
            kind,
            path: path.as_bytes(),
            mode,
            ..Entry::default()
        };
        let tar = Tar::new()
            .entry(entry(b'0', "file", 0o400))
            .entry(entry(b'5', "folder", 0o500))
            .file("late/file", "x")
            .entry(entry(b'5', "late", 0o500));
        unpack(tar, &dest);
        assert_eq!(mode(&dest.join("file")), 0o600);
        assert_eq!(mode(&dest.join("folder")), 0o700);
        assert_eq!(mode(&dest.join("late")), 0o700);
    }

    #[test]
    fn permissions_and_times_are_not_applied_through_a_link() {
        let temp = TempDir::new();
        let victim = temp.join("victim");
        fs::create_dir(&victim).unwrap();
        fs::set_permissions(&victim, fs::Permissions::from_mode(0o755)).unwrap();
        let before = fs::metadata(&victim).unwrap().modified().unwrap();
        let dest = temp.join("out");
        let tar = Tar::new()
            .folder("inside")
            .symlink("link", "../victim")
            .symlink("way", "inside");
        let entry = |path| Entry {
            kind: b'5',
            path,
            mode: 0o700,
            ..Entry::default()
        };
        unpack(tar.entry(entry(b"link")).entry(entry(b"way")), &dest);
        assert_eq!(mode(&victim), 0o755);
        assert_eq!(fs::metadata(&victim).unwrap().modified().unwrap(), before);
        assert_eq!(mode(&dest.join("inside")), 0o755);
    }

    #[test]
    fn a_dangling_link_at_the_destination_counts_as_existing() {
        let temp = TempDir::new();
        let dest = temp.join("out");
        symlink("elsewhere", &dest).unwrap();
        let result = try_unpack(Tar::new().file("f", "x"), &dest);
        assert!(matches!(result, Err(Error::DestinationExists { .. })));
        let result = unpack_gz(fixture("notes.gz"), &dest, options());
        assert!(matches!(result, Err(Error::DestinationExists { .. })));
        assert_eq!(temp.list(), ["out"]);
    }
}

#[test]
fn a_destination_that_exists_is_left_as_it_is() {
    let temp = TempDir::new();
    fs::create_dir(temp.join("folder")).unwrap();
    fs::write(temp.join("folder/hello.txt"), "mine").unwrap();
    fs::write(temp.join("file"), "mine").unwrap();
    for dest in ["folder", "file"] {
        let dest = temp.join(dest);
        for result in [
            unpack_tar(fixture("gnutar-ustar.tar"), &dest, options()),
            unpack_tar_gz(fixture("gnutar-ustar.tar.gz"), &dest, options()),
            unpack_gz(fixture("notes.gz"), &dest, options()),
        ] {
            match result {
                Err(Error::DestinationExists { path, .. }) => assert_eq!(path, dest),
                other => panic!("{other:?}"),
            }
        }
    }
    assert_eq!(temp.list(), ["file", "folder/", "folder/hello.txt"]);
    assert_eq!(fs::read(temp.join("folder/hello.txt")).unwrap(), b"mine");
    assert_eq!(fs::read(temp.join("file")).unwrap(), b"mine");
}

fn limited(max_bytes: u64, max_files: u64) -> Options<'static> {
    Options::new(Limits {
        max_bytes,
        max_files,
    })
}

#[test]
fn more_bytes_than_allowed_stop_the_run() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let tar = Tar::new().file("a", "12345").file("b", "67890").finish();
    unpack_tar(&tar[..], temp.join("exact"), limited(10, 100)).unwrap();
    let sparse = || fixture("sparse-pax-1.0.tar.gz");
    unpack_tar_gz(sparse(), temp.join("sparse"), limited(700_000, 100)).unwrap();
    for (case, result) in [
        ("tar", unpack_tar(&tar[..], &dest, limited(9, 100))),
        (
            "holes",
            unpack_tar_gz(sparse(), &dest, limited(699_999, 100)),
        ),
        (
            "gz",
            unpack_gz(fixture("notes.gz"), &dest, limited(10, 100)),
        ),
    ] {
        let limit = matches!(
            result,
            Err(Error::LimitReached {
                limit: Limit::Bytes,
                ..
            })
        );
        assert!(limit, "{case}: {result:?}");
        assert!(fs::symlink_metadata(&dest).is_err(), "{case}");
    }
}

#[test]
fn a_size_the_archive_only_declares_does_not_count() {
    let temp = TempDir::new();
    let entry = Entry {
        path: b"file",
        ..Entry::default()
    };
    let tar = Tar::new()
        .header(&entry, b"77777777777\0", |_| {})
        .raw(b"12345");
    let result = unpack_tar(&tar.unfinished()[..], temp.join("out"), limited(10, 100));
    assert!(matches!(result, Err(Error::Damaged { .. })), "{result:?}");
}

#[test]
fn more_files_than_allowed_stop_the_run() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    for (tar, count) in [
        (Tar::new().file("a", "").file("b", "").symlink("c", "a"), 3),
        (Tar::new().file("one/two/three", "").file("one/four", ""), 4),
        (
            Tar::new()
                .hard_link("a", "nothing")
                .hard_link("b", "nothing"),
            2,
        ),
        (Tar::new().folder("./").file("a", ""), 1),
    ] {
        let tar = tar.finish();
        let result = unpack_tar(&tar[..], &dest, limited(10, count - 1));
        let limit = matches!(
            result,
            Err(Error::LimitReached {
                limit: Limit::Files,
                ..
            })
        );
        assert!(limit, "{count}: {result:?}");
        assert!(temp.list().is_empty());
        unpack_tar(&tar[..], &dest, limited(10, count)).unwrap();
        fs::remove_dir_all(&dest).unwrap();
    }
    let result = unpack_gz(fixture("notes.gz"), &dest, limited(100, 0));
    assert!(matches!(
        result,
        Err(Error::LimitReached {
            limit: Limit::Files,
            ..
        })
    ));
}
