use std::cell::Cell;
use std::fs;
use std::io::{self, Read};
use std::ops::ControlFlow;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use justzip::{Error, Options, unpack_gz, unpack_tar, unpack_tar_gz};

use crate::common::{Entry, Tar, TempDir, at, bytes, fixture, list, modified, options, try_unpack};

fn content(size: usize) -> String {
    (0..size)
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect()
}

#[test]
fn progress_counts_the_bytes_read_from_the_archive() {
    let temp = TempDir::new();
    let size = fixture("gnutar-pax.tar.gz").metadata().unwrap().len();
    let seen = Cell::new(0);
    let report = |read| {
        assert!(read >= seen.get());
        seen.set(read);
        ControlFlow::Continue(())
    };
    let archive = fixture("gnutar-pax.tar.gz");
    unpack_tar_gz(archive, temp.join("gz"), options().on_progress(report)).unwrap();
    assert_eq!(seen.get(), size);

    let tar = Tar::new().file("a", &content(1_000_000)).finish();
    let mut seen = Vec::new();
    let report = |read| {
        seen.push(read);
        ControlFlow::Continue(())
    };
    unpack_tar(&tar[..], temp.join("tar"), options().on_progress(report)).unwrap();
    seen.dedup();
    assert!(seen.len() > 10 && seen.is_sorted(), "{seen:?}");
    assert!(*seen.last().unwrap() <= tar.len() as u64);
}

fn counting(calls: &Cell<u32>) -> Options<'_> {
    calls.set(0);
    options().on_progress(|_| {
        calls.set(calls.get() + 1);
        ControlFlow::Continue(())
    })
}

#[test]
fn progress_is_reported_while_little_input_becomes_much_output() {
    let temp = TempDir::new();
    let calls = Cell::new(0);
    unpack_gz(fixture("zeros.gz"), temp.join("gz"), counting(&calls)).unwrap();
    assert!(calls.get() > 50, "{calls:?}");

    let records = [
        ("GNU.sparse.major", "0"),
        ("GNU.sparse.minor", "1"),
        ("GNU.sparse.size", "9000000"),
        ("GNU.sparse.map", "0,1"),
    ];
    let hole = Tar::new().pax(b'x', &records).file("hole", "1").finish();
    unpack_tar(&hole[..], temp.join("tar"), counting(&calls)).unwrap();
    assert!(calls.get() > 8, "{calls:?}");
}

#[test]
fn progress_is_reported_between_entries_without_content() {
    let temp = TempDir::new();
    let calls = Cell::new(0);
    let tar = (0..100).fold(Tar::new(), |tar, i| tar.file(&i.to_string(), ""));
    unpack_tar(&tar.finish()[..], temp.join("out"), counting(&calls)).unwrap();
    assert!(calls.get() >= 100, "{calls:?}");
}

#[test]
fn progress_is_reported_while_input_is_passed_over() {
    let temp = TempDir::new();
    let mut gz = bytes("notes.gz");
    gz.resize(2_000_000, 0);
    let calls = Cell::new(0);
    unpack_gz(&gz[..], temp.join("out"), counting(&calls)).unwrap();
    assert!(calls.get() > 20, "{calls:?}");
}

struct InterruptedAtFirst<R>(R, bool);

impl<R: Read> Read for InterruptedAtFirst<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.1 = !self.1;
        if self.1 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.0.read(buffer)
    }
}

#[test]
fn a_read_that_was_interrupted_is_tried_again() {
    let temp = TempDir::new();
    let archive = InterruptedAtFirst(fixture("notes.gz"), false);
    unpack_gz(archive, temp.join("out"), options()).unwrap();
}

fn stop_after(calls: u32) -> impl FnMut(u64) -> ControlFlow<()> {
    let mut left = calls;
    move |_| {
        if left == 0 {
            return ControlFlow::Break(());
        }
        left -= 1;
        ControlFlow::Continue(())
    }
}

#[test]
fn nothing_is_left_after_a_stop() {
    let temp = TempDir::new();
    let tar = Tar::new()
        .file("a", &content(300_000))
        .file("b/c", &content(300_000))
        .finish();
    let mut stopped = 0;
    for calls in 0.. {
        match unpack_tar(
            &tar[..],
            temp.join("out"),
            options().on_progress(stop_after(calls)),
        ) {
            Err(Error::Stopped) => stopped += 1,
            Ok(_) => break,
            other => panic!("{other:?}"),
        }
        assert!(temp.list().is_empty(), "after {calls}");
    }
    assert!(stopped > 10);
    fs::remove_dir_all(temp.join("out")).unwrap();
    for calls in [0, 1, 20] {
        let options = options()
            .keep_completed_files(true)
            .on_progress(stop_after(calls));
        let result = unpack_gz(fixture("zeros.gz"), temp.join("out"), options);
        assert!(matches!(result, Err(Error::Stopped)), "{result:?}");
        assert!(temp.list().is_empty(), "gz after {calls}");
    }
}

fn cut_in_the_last_file() -> Vec<u8> {
    let tar = Tar::new()
        .folder("folder")
        .file("folder/one", "one")
        .file("two", "two")
        .symlink("link", "two")
        .file("folder/last", &content(200_000));
    let mut tar = tar.unfinished();
    tar.truncate(tar.len() - 100_000);
    tar
}

#[test]
fn nothing_is_left_after_a_failure() {
    let temp = TempDir::new();
    let result = unpack_tar(&cut_in_the_last_file()[..], temp.join("out"), options());
    assert!(matches!(result, Err(Error::Damaged { .. })));
    assert!(temp.list().is_empty());
}

#[test]
fn completed_files_stay_where_the_app_asks_for_it() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let options = options().keep_completed_files(true);
    let result = unpack_tar(&cut_in_the_last_file()[..], &dest, options);
    assert!(matches!(result, Err(Error::Damaged { .. })));
    assert_eq!(list(&dest), ["folder/", "folder/one", "link", "two"]);
    assert_eq!(fs::read(dest.join("folder/one")).unwrap(), b"one");
    assert_eq!(fs::read(dest.join("two")).unwrap(), b"two");
    assert_eq!(modified(&dest.join("folder")), at(1_000_000_000));
}

fn keep(tar: &[u8], dest: &Path) {
    let result = unpack_tar(tar, dest, options().keep_completed_files(true));
    assert!(matches!(result, Err(Error::Damaged { .. })), "{result:?}");
}

#[test]
fn an_earlier_copy_stays_when_the_one_replacing_it_is_cut_short() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let mut tar = Tar::new()
        .file("file", "whole")
        .file("file", &content(100_000))
        .unfinished();
    tar.truncate(tar.len() - 50_000);
    keep(&tar, &dest);
    assert_eq!(list(&dest), ["file"]);
    assert_eq!(fs::read(dest.join("file")).unwrap(), b"whole");
}

#[test]
fn no_link_that_points_outside_stays_with_the_completed_files() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let tar = Tar::new()
        .file("deep/er/file", "x")
        .symlink("way", "deep/er")
        .symlink("out", "way/../..")
        .folder("way")
        .raw(&[1; 512]);
    keep(&tar.unfinished(), &dest);
    assert_eq!(list(&dest), ["deep/", "deep/er/", "deep/er/file", "way/"]);
}

#[test]
fn no_folder_stays_when_no_file_was_completed() {
    let temp = TempDir::new();
    keep(
        &Tar::new().folder("folder").raw(&[1; 512]).unfinished(),
        &temp.join("out"),
    );
    assert!(temp.list().is_empty());
}

#[test]
fn folders_nested_too_deep_to_hold_open_at_once_are_removed() {
    let temp = TempDir::new();
    let depth = if cfg!(windows) { 300 } else { 1_900 };
    let path = "d/".repeat(depth) + "file";
    let tar = Tar::new()
        .pax(b'x', &[("path", &path)])
        .file("", "x")
        .raw(&[1; 512]);
    let result = unpack_tar(&tar.unfinished()[..], temp.join("out"), {
        justzip::Options::new(justzip::Limits {
            max_bytes: 10,
            max_files: 10_000,
        })
    });
    assert!(
        matches!(result, Err(Error::Damaged { .. } | Error::Io(_))),
        "{result:?}"
    );
    assert!(temp.list().is_empty());
}

fn panics_at_the_fourth_call(calls: &Cell<u32>) -> Options<'_> {
    calls.set(0);
    options().on_progress(|_| {
        calls.set(calls.get() + 1);
        assert!(calls.get() < 4, "the app's own mistake");
        ControlFlow::Continue(())
    })
}

#[test]
fn nothing_is_left_when_the_apps_callback_panics() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let calls = Cell::new(0);
    let tar = Tar::new()
        .file("a", "a")
        .file("b", &content(100_000))
        .finish();
    let run = || unpack_tar(&tar[..], &dest, panics_at_the_fourth_call(&calls));
    assert!(catch_unwind(AssertUnwindSafe(run)).is_err());
    assert!(temp.list().is_empty());
    let run = || {
        unpack_gz(
            fixture("zeros.gz"),
            &dest,
            panics_at_the_fourth_call(&calls),
        )
    };
    assert!(catch_unwind(AssertUnwindSafe(run)).is_err());
    assert!(temp.list().is_empty());
}

#[cfg(windows)]
mod held_open {
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use super::*;

    fn stop_and_hold(
        held: &str,
        time: Option<Duration>,
        unpack: impl FnOnce(Options<'_>) -> Error,
    ) -> Error {
        let mut calls = 0;
        let mut release = None;
        let error = unpack(options().on_progress(|_| {
            calls += 1;
            if calls < 3 {
                return ControlFlow::Continue(());
            }
            let file = OpenOptions::new()
                .read(true)
                .share_mode(3)
                .open(held)
                .unwrap();
            let (done, is_done) = mpsc::channel::<()>();
            let holder = thread::spawn(move || {
                match time {
                    Some(time) => thread::sleep(time),
                    None => is_done.recv().unwrap_or(()),
                }
                drop(file);
            });
            release = Some((done, holder));
            ControlFlow::Break(())
        }));
        let (done, holder) = release.unwrap();
        drop(done);
        holder.join().unwrap();
        error
    }

    fn check(time: Option<Duration>) {
        let left_behind = time.is_none();
        let temp = TempDir::new();
        let dest = temp.join("out");
        let tar = Tar::new()
            .file("a", "a")
            .file("b", &content(400_000))
            .finish();
        let held = dest.join("a");
        for (held, error) in [
            (&held, {
                stop_and_hold(held.to_str().unwrap(), time, |options| {
                    unpack_tar(&tar[..], &dest, options).unwrap_err()
                })
            }),
            (&dest, {
                fs::remove_dir_all(&dest).ok();
                stop_and_hold(dest.to_str().unwrap(), time, |options| {
                    unpack_gz(fixture("zeros.gz"), &dest, options).unwrap_err()
                })
            }),
        ] {
            match error {
                Error::LeftBehind { cause, path, .. } if left_behind => {
                    assert!(matches!(*cause, Error::Stopped));
                    assert!(held.starts_with(path));
                }
                Error::Stopped if !left_behind => assert!(!held.exists()),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn a_file_another_program_holds_for_a_moment_is_removed_after_it() {
        check(Some(Duration::from_millis(200)));
    }

    #[test]
    fn what_cannot_be_removed_is_named_in_the_error() {
        check(None);
    }
}

struct FailsAfter<R>(R);

impl<R: Read> Read for FailsAfter<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self.0.read(buffer)? {
            0 => Err(io::Error::other("the disk is gone")),
            read => Ok(read),
        }
    }
}

#[test]
fn failures_are_told_apart() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let tar = Tar::new().file("a", "content").unfinished();

    let result = unpack_tar(FailsAfter(&tar[..]), &dest, options());
    assert!(matches!(&result, Err(Error::Io(error)) if error.to_string() == "the disk is gone"));
    let result = unpack_tar(&tar[..], temp.join("no/such/folder"), options());
    assert!(matches!(&result, Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound));

    let result = unpack_tar(&b""[..], &dest, options());
    assert!(
        matches!(result, Err(Error::Damaged { .. })),
        "empty: {result:?}"
    );
    let result = unpack_tar(&[7; 5000][..], &dest, options());
    assert!(
        matches!(result, Err(Error::Damaged { .. })),
        "no tar: {result:?}"
    );
    let result = unpack_tar_gz(fixture("notes.gz"), &dest, options());
    assert!(
        matches!(result, Err(Error::Damaged { .. })),
        "gz of a file: {result:?}"
    );
    let star = Entry {
        kind: b'S',
        path: b"sparse",
        ..Entry::default()
    };
    let result = try_unpack(Tar::new().entry(star), &dest);
    assert!(
        matches!(result, Err(Error::Unsupported { .. })),
        "star: {result:?}"
    );
    assert!(temp.list().is_empty());
}

#[test]
fn damage_after_the_last_entry_of_a_tar_gz_is_noticed() {
    let temp = TempDir::new();
    let mut gz = bytes("gnutar-pax.tar.gz");
    let end = gz.len();
    gz[end - 5] ^= 1;
    let result = unpack_tar_gz(&gz[..], temp.join("out"), options());
    assert!(matches!(result, Err(Error::Damaged { .. })), "{result:?}");
    assert!(temp.list().is_empty());
}

fn is_damaged_tar(tar: &[u8]) -> bool {
    let temp = TempDir::new();
    let result = unpack_tar(tar, temp.join("out"), options());
    assert!(temp.list().is_empty());
    match result {
        Err(Error::Damaged { .. }) => true,
        Err(Error::Unsupported { .. }) => false,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_tar_cut_short_anywhere_in_an_entry_is_damaged() {
    let tar = Tar::new()
        .pax(b'x', &[("path", "name")])
        .file("", &content(600))
        .unfinished();
    for length in [1, 511, 513, 1023, 1024, 1025, 1535, 1536, 2000, 2136, 2559] {
        assert!(is_damaged_tar(&tar[..length]), "{length}");
    }
    let long_name = Entry {
        kind: b'L',
        path: b"long",
        content: b"name\0",
        ..Entry::default()
    };
    assert!(is_damaged_tar(
        &Tar::new().file("a", "").entry(long_name).finish()
    ));
}

#[test]
fn a_tar_that_ends_without_blocks_of_zeros_unpacks() {
    let temp = TempDir::new();
    let tar = Tar::new().file("a", "x").unfinished();
    unpack_tar(&tar[..], temp.join("none"), options()).unwrap();
    let one = Tar::new().file("a", "x").raw(&[0; 512]).unfinished();
    unpack_tar(&one[..], temp.join("one"), options()).unwrap();
    assert_eq!(list(&temp.join("one")), ["a"]);
}

#[test]
fn an_entry_after_a_single_block_of_zeros_is_not_lost_in_silence() {
    assert!(is_damaged_tar(
        &Tar::new()
            .file("a", "")
            .raw(&[0; 512])
            .file("b", "")
            .finish()
    ));
}

#[test]
fn a_header_that_was_changed_is_damaged() {
    let mut tar = Tar::new().file("a", "").file("b", "").finish();
    tar[512] = b'c';
    assert!(is_damaged_tar(&tar));
    let entry = Entry {
        path: b"a",
        ..Entry::default()
    };
    for size in [
        &b"0000000008\0"[..],
        b"-0000000001",
        b"\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff",
    ] {
        assert!(
            is_damaged_tar(&Tar::new().header(&entry, size, |_| {}).finish()),
            "{size:?}"
        );
    }
}

#[test]
fn a_malformed_extended_header_is_damaged() {
    for records in [
        "9 path=a",
        "99 path=a\n",
        "0 path=a\n",
        "x path=a\n",
        "11 path=a\n",
        "8 path=a\n",
        "7 path\n",
        "path=a\n",
        "10 size=x\n",
        "11 size=-1\n",
        "32 size=99999999999999999999999\n",
        "11 path=a\0\n",
    ] {
        let content = records.as_bytes();
        let pax = Entry {
            kind: b'x',
            path: b"pax",
            content,
            ..Entry::default()
        };
        assert!(
            is_damaged_tar(&Tar::new().entry(pax).file("a", "").finish()),
            "{records:?}"
        );
    }
}

#[test]
fn a_wrong_map_of_a_sparse_file_is_damaged() {
    let sparse = |size: &str, map: &str| {
        let records = [
            ("GNU.sparse.major", "0"),
            ("GNU.sparse.minor", "1"),
            ("GNU.sparse.size", size),
            ("GNU.sparse.map", map),
        ];
        Tar::new()
            .pax(b'x', &records)
            .file("sparse", "12345")
            .finish()
    };
    let temp = TempDir::new();
    unpack_tar(&sparse("9", "1,2,5,3")[..], temp.join("out"), options()).unwrap();
    assert_eq!(
        fs::read(temp.join("out/sparse")).unwrap(),
        b"\x0012\0\x00345\0"
    );
    for (case, size, map) in [
        ("past the end", "7", "1,2,5,3"),
        ("overlapping", "9", "1,3,3,2"),
        ("out of order", "9", "5,3,1,2"),
        ("less than is stored", "9", "1,2,5,2"),
        ("more than is stored", "9", "1,2,5,4"),
        ("half a pair", "9", "1,5,7"),
        ("too large to add", "9", "1,2,5,18446744073709551615"),
    ] {
        assert!(is_damaged_tar(&sparse(size, map)), "{case}");
    }
}

#[test]
fn a_map_stored_with_a_sparse_file_has_to_fit_it() {
    let sparse = |content: &str| {
        let records = [
            ("GNU.sparse.major", "1"),
            ("GNU.sparse.minor", "0"),
            ("GNU.sparse.name", "real"),
            ("GNU.sparse.realsize", "9"),
        ];
        Tar::new()
            .pax(b'x', &records)
            .file("sparse", content)
            .finish()
    };
    let padded = |map: &str, data: &str| map.to_string() + &"\0".repeat(512 - map.len()) + data;
    let temp = TempDir::new();
    unpack_tar(
        &sparse(&padded("1\n4\n5\n", "12345"))[..],
        temp.join("out"),
        options(),
    )
    .unwrap();
    assert_eq!(fs::read(temp.join("out/real")).unwrap(), b"\0\0\0\x0012345");
    for (case, content) in [
        ("no whole block", "1\n4\n5\n".to_string()),
        ("no number", padded("1\nx\n5\n", "12345")),
        ("more pairs than there are", padded("2\n4\n5\n", "12345")),
        (
            "a count too large",
            padded("18446744073709551615\n4\n5\n", "12345"),
        ),
    ] {
        assert!(is_damaged_tar(&sparse(&content)), "{case}");
    }
}

#[test]
fn extended_headers_in_a_row_share_one_limit() {
    let half = "c".repeat(5 << 20);
    for kinds in [b"xx", b"gg", b"gx"] {
        let tar = kinds.iter().fold(Tar::new(), |tar, &kind| {
            tar.pax(kind, &[("comment", &half)])
        });
        assert!(!is_damaged_tar(&tar.file("a", "").finish()), "{kinds:?}");
    }
    let temp = TempDir::new();
    let one = || {
        Tar::new()
            .pax(b'x', &[("comment", &half)])
            .file("a", "")
            .unfinished()
    };
    let tar = Tar::new().raw(&one()).raw(&one()).finish();
    unpack_tar(&tar[..], temp.join("out"), options()).unwrap();
}

#[test]
fn a_map_in_a_global_header_belongs_to_no_file() {
    let temp = TempDir::new();
    let records = [
        ("GNU.sparse.major", "0"),
        ("GNU.sparse.minor", "1"),
        ("GNU.sparse.map", "0,1"),
    ];
    let tar = Tar::new().pax(b'g', &records).file("a", "plain").finish();
    unpack_tar(&tar[..], temp.join("out"), options()).unwrap();
    assert_eq!(fs::read(temp.join("out/a")).unwrap(), b"plain");
}

#[test]
fn what_is_not_supported_is_told_apart_from_damage() {
    let records = [
        ("GNU.sparse.major", "2"),
        ("GNU.sparse.minor", "0"),
        ("GNU.sparse.size", "1"),
    ];
    assert!(!is_damaged_tar(
        &Tar::new().pax(b'x', &records).file("sparse", "").finish()
    ));
    for kind in [b'x', b'g', b'L', b'K'] {
        let entry = Entry {
            kind,
            path: b"large",
            ..Entry::default()
        };
        let tar = Tar::new()
            .file("a", "")
            .header(&entry, b"00040000001\0", |_| {});
        assert!(!is_damaged_tar(&tar.finish()), "{}", char::from(kind));
    }
}
