use std::cell::Cell;
use std::fs;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::ops::{ControlFlow, Range};
use std::path::Path;

use justzip::{Error, Limit, Options, Report, SkipReason, unpack_zip};

use crate::common::{
    TempDir, UNIX, Zip, ZipEntry, aes_extra, bytes, encrypted_entries, fixture, limited, list,
    options, skipped, stop_after, try_unpack_zip, unsupported_entries,
};

fn text() -> String {
    (1..=400).map(|number| format!("{number}\n")).collect()
}

fn check_files(folder: &Path) {
    let read = |name: &str| fs::read_to_string(folder.join(name)).unwrap();
    assert_eq!(read("text.txt"), text());
    assert_eq!(read("small.txt"), "hello\n");
}

#[test]
fn a_zip_other_tools_encrypted_unpacks_with_its_password() {
    let all = ["empty.txt", "small.txt", "text.txt"];
    for (name, folders, files) in [
        (
            "7zip-aes.zip",
            &["aes128", "aes192", "aes256"][..],
            &all[..],
        ),
        ("7zip-zipcrypto.zip", &["secret"], &all),
        ("bsdtar-aes128.zip", &["secret"], &all),
        ("bsdtar-aes256.zip", &["secret"], &all),
        ("bsdtar-zipcrypt.zip", &["secret"], &all),
        (
            "infozip-zipcrypto.zip",
            &["secret"],
            &["empty.txt", "link", "small.txt", "text.txt"],
        ),
        ("infozip-zipcloak.zip", &["secret"], &all[1..]),
    ] {
        let temp = TempDir::new();
        let dest = temp.join("out");
        let options = options().password("secret");
        let report = unpack_zip(fixture(name), &dest, options)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(report.skipped().is_empty(), "{name}");
        let mut expected = Vec::new();
        for folder in folders {
            expected.push(format!("{folder}/"));
            expected.extend(files.iter().map(|file| format!("{folder}/{file}")));
            check_files(&dest.join(folder));
        }
        assert_eq!(list(&dest), expected, "{name}");
    }
}

#[test]
fn an_encrypted_link_unpacks_to_a_link() {
    let temp = TempDir::new();
    let dest = temp.join("out");
    let options = options().password("secret");
    unpack_zip(fixture("infozip-zipcrypto.zip"), &dest, options).unwrap();
    let target = fs::read_link(dest.join("secret/link")).unwrap();
    assert_eq!(target, Path::new("text.txt"));
}

struct FewAtOnce<'z> {
    zip: Cursor<&'z [u8]>,
    most: usize,
}

impl Read for FewAtOnce<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let most = buffer.len().min(self.most);
        self.zip.read(&mut buffer[..most])
    }
}

impl Seek for FewAtOnce<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.zip.seek(position)
    }
}

#[test]
fn an_encrypted_entry_unpacks_however_its_bytes_arrive() {
    for name in ["7zip-aes.zip", "bsdtar-aes256.zip", "bsdtar-zipcrypt.zip"] {
        let zip = bytes(name);
        for most in [1, 7, 16, 100] {
            let temp = TempDir::new();
            let dest = temp.join("out");
            let zip = FewAtOnce {
                zip: Cursor::new(&zip),
                most,
            };
            unpack_zip(zip, &dest, options().password("secret")).unwrap();
            let folder = list(&dest).remove(0);
            check_files(&dest.join(folder));
        }
    }
}

fn refused(zip: &[u8], options: Options<'_>) -> Error {
    let temp = TempDir::new();
    let error = try_unpack_zip(zip, &temp.join("out"), options.keep_completed_files(true));
    let error = error.unwrap_err();
    assert!(temp.list().is_empty(), "{error:?}");
    error
}

fn wrong_entries(error: Error) -> Vec<String> {
    match error {
        Error::WrongPassword { entries, .. } => entries.iter().map(ToString::to_string).collect(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_wrong_password_is_found_before_anything_is_written() {
    let all = ["empty.txt", "small.txt", "text.txt"].map(|name| format!("secret/{name}"));
    for (name, expected) in [
        ("7zip-zipcrypto.zip", &all[..]),
        ("bsdtar-aes128.zip", &all[1..]),
        ("bsdtar-aes256.zip", &all[1..]),
        ("bsdtar-zipcrypt.zip", &all[1..]),
        ("infozip-zipcloak.zip", &all[1..]),
    ] {
        for skip in [false, true] {
            let options = options().password("wrong").skip_unreadable_entries(skip);
            let wrong = wrong_entries(refused(&bytes(name), options));
            assert_eq!(wrong, expected, "{name} {skip}");
        }
    }
    let wrong = wrong_entries(refused(&bytes("7zip-aes.zip"), options().password("wrong")));
    assert_eq!(wrong.len(), 9);
}

#[test]
fn entries_the_password_does_not_fit_are_told_from_those_it_fits() {
    let zip = bytes("7zip-two-passwords.zip");
    for (password, fits, other) in [
        ("first", "small.txt", "text.txt"),
        ("second", "text.txt", "small.txt"),
    ] {
        let wrong = wrong_entries(refused(&zip, options().password(password)));
        assert_eq!(wrong, [other]);

        let temp = TempDir::new();
        let options = options().password(password).skip_unreadable_entries(true);
        let report = try_unpack_zip(&zip, &temp.join("out"), options).unwrap();
        assert_eq!(
            skipped(&report),
            [(other.to_string(), SkipReason::WrongPassword)]
        );
        assert_eq!(temp.list(), ["out/".to_string(), format!("out/{fits}")]);
    }
}

#[test]
fn a_typing_mistake_zipcrypto_lets_through_is_still_a_wrong_password() {
    let zip = bytes("7zip-zipcrypto.zip");
    let empty = "secret/empty.txt";
    let (mut empty_passed, mut other_passed) = (false, false);
    for number in 0..100_000 {
        let options = || options().password(format!("wrong {number}"));
        let wrong = wrong_entries(refused(&zip, options()));
        if wrong.len() == 3 {
            continue;
        }
        let with_option = wrong_entries(refused(&zip, options().skip_unreadable_entries(true)));
        assert!(with_option.iter().filter(|name| *name != empty).count() == 2);
        empty_passed |= !wrong.iter().any(|name| name == empty);
        other_passed |= wrong.iter().filter(|name| *name != empty).count() < 2;
        if empty_passed && other_passed {
            return;
        }
    }
    panic!("no password passed by chance: {empty_passed} {other_passed}");
}

struct Sample {
    zip: Vec<u8>,
    header: usize,
    content: Range<usize>,
}

impl Sample {
    fn new(fixture: &str, entry: &str) -> Self {
        let zip = bytes(fixture);
        let header = (0..zip.len())
            .find(|&at| {
                zip[at..].starts_with(b"PK\x01\x02") && zip[at + 46..].starts_with(entry.as_bytes())
            })
            .unwrap();
        let number = |at: usize, count: usize| {
            let bytes = zip[at..at + count].iter().rev();
            bytes.fold(0, |number, &byte| number << 8 | usize::from(byte))
        };
        let local = number(header + 42, 4);
        let start = local + 30 + number(local + 26, 2) + number(local + 28, 2);
        let content = start..start + number(header + 20, 4);
        Self {
            zip,
            header,
            content,
        }
    }

    fn aes_field(&self) -> usize {
        let from = self.header;
        let found = self.zip[from..]
            .windows(4)
            .position(|bytes| bytes == [0x01, 0x99, 7, 0]);
        from + found.unwrap() + 4
    }
}

const CHECKSUM: usize = 16;
const SIZE: usize = 24;

#[test]
fn an_entry_whose_content_is_not_right_is_not_accepted() {
    let content = |sample: &Sample| sample.content.start + 20;
    let last = |sample: &Sample| sample.content.end - 1;
    let checksum = |sample: &Sample| sample.header + CHECKSUM;
    let size = |sample: &Sample| sample.header + SIZE;
    type Place = fn(&Sample) -> usize;
    for (case, name, entry, place) in [
        (
            "AE-1, content",
            "bsdtar-aes128.zip",
            "secret/text.txt",
            content as Place,
        ),
        ("AE-1, code", "bsdtar-aes128.zip", "secret/text.txt", last),
        (
            "AE-1, checksum",
            "bsdtar-aes256.zip",
            "secret/text.txt",
            checksum,
        ),
        ("AE-2, content", "7zip-aes.zip", "aes256/text.txt", content),
        ("AE-2, code", "7zip-aes.zip", "aes192/text.txt", last),
        (
            "AE-2, code of an empty file",
            "7zip-aes.zip",
            "aes128/empty.txt",
            last,
        ),
        ("AE-2, size", "7zip-aes.zip", "aes128/text.txt", size),
        (
            "ZipCrypto, DEFLATE",
            "7zip-zipcrypto.zip",
            "secret/text.txt",
            content,
        ),
        (
            "ZipCrypto, stored",
            "7zip-zipcrypto.zip",
            "secret/small.txt",
            last,
        ),
        (
            "ZipCrypto, checksum",
            "bsdtar-zipcrypt.zip",
            "secret/text.txt",
            checksum,
        ),
    ] {
        let mut sample = Sample::new(name, entry);
        let place = place(&sample);
        sample.zip[place] ^= 1;
        let temp = TempDir::new();
        let options = options()
            .password("secret")
            .keep_completed_files(true)
            .skip_unreadable_entries(true);
        match try_unpack_zip(&sample.zip, &temp.join("out"), options) {
            Err(Error::WrongPasswordOrDamaged { name, .. }) => {
                assert_eq!(name.to_string(), entry, "{case}");
            }
            other => panic!("{case}: {other:?}"),
        }
        assert!(!temp.join("out").join(entry).exists(), "{case}");
    }
}

fn with_a_wrong_check_byte(fixture: &str, entry: &str) -> Vec<u8> {
    let mut sample = Sample::new(fixture, entry);
    sample.zip[sample.content.start + 11] ^= 1;
    sample.zip
}

#[test]
fn an_entry_that_only_seems_to_fit_is_skipped_where_the_password_failed_another() {
    let name = "infozip-zipcrypto.zip";
    let text = Sample::new(name, "secret/text.txt");
    for place in [
        text.content.start + 20,
        text.header + CHECKSUM,
        text.header + SIZE,
    ] {
        let mut zip = with_a_wrong_check_byte(name, "secret/small.txt");
        zip[place] ^= 1;
        let temp = TempDir::new();
        let options = options().password("secret").skip_unreadable_entries(true);
        let report = try_unpack_zip(&zip, &temp.join("out"), options).unwrap();
        let wrong = |name: &str| (name.to_string(), SkipReason::WrongPassword);
        assert_eq!(
            skipped(&report),
            [wrong("secret/text.txt"), wrong("secret/small.txt")]
        );
        assert_eq!(
            list(&temp.join("out")),
            ["secret/", "secret/empty.txt", "secret/link"]
        );
    }
}

#[test]
fn the_limit_holds_while_content_is_checked_before_writing() {
    let text = text().len() as u64;
    let small = 6;
    for (wrong, size) in [
        ("secret/small.txt", text),
        ("secret/empty.txt", small + text),
    ] {
        let zip = with_a_wrong_check_byte("7zip-zipcrypto.zip", wrong);
        let options = |max_bytes| {
            let options = limited(max_bytes, 10).password("secret");
            options.skip_unreadable_entries(true)
        };
        let error = refused(&zip, options(size - 1));
        let limit = Limit::Bytes;
        assert!(matches!(error, Error::LimitReached { limit: found, .. } if found == limit));
        let temp = TempDir::new();
        try_unpack_zip(&zip, &temp.join("out"), options(size)).unwrap();
    }
}

#[test]
fn a_file_without_encryption_does_not_make_a_password_fit() {
    let zip = encrypted(0, &[0; 100], b"").finish();
    let options = options().password("wrong").skip_unreadable_entries(true);
    assert_eq!(wrong_entries(refused(&zip, options)), ["locked"]);
}

#[test]
fn a_damaged_aes_entry_is_not_taken_for_one_with_another_password() {
    let name = "7zip-aes.zip";
    let mut sample = Sample::new(name, "aes256/text.txt");
    let salt = 8;
    sample.zip[Sample::new(name, "aes128/small.txt").content.start + salt] ^= 1;
    sample.zip[sample.content.start + 20] ^= 1;
    let temp = TempDir::new();
    let options = options().password("secret").skip_unreadable_entries(true);
    let error = try_unpack_zip(&sample.zip, &temp.join("out"), options).unwrap_err();
    assert!(
        matches!(&error, Error::WrongPasswordOrDamaged { name, .. } if name.to_string() == "aes256/text.txt"),
        "{error:?}"
    );
}

#[test]
fn an_entry_that_stores_no_checksum_is_not_held_to_one() {
    let mut sample = Sample::new("7zip-aes.zip", "aes256/text.txt");
    sample.zip[sample.header + CHECKSUM] ^= 1;
    let temp = TempDir::new();
    let options = options().password("secret");
    try_unpack_zip(&sample.zip, &temp.join("out"), options).unwrap();
}

#[test]
fn the_authentication_code_covers_data_behind_the_compressed_content() {
    let mut sample = Sample::new("7zip-data-behind-deflate.zip", "data-behind-deflate.bin");
    let method = sample.aes_field() + 5;
    sample.zip[method] = 8;
    sample.zip[sample.header + SIZE] = 0;
    let unpacks = |zip: &[u8]| {
        let temp = TempDir::new();
        let zip = FewAtOnce {
            zip: Cursor::new(zip),
            most: 1,
        };
        unpack_zip(zip, temp.join("out"), options().password("secret"))
    };
    unpacks(&sample.zip).unwrap();
    let last_of_content = sample.content.end - 11;
    sample.zip[last_of_content] ^= 1;
    assert!(matches!(
        unpacks(&sample.zip),
        Err(Error::WrongPasswordOrDamaged { .. })
    ));
}

#[test]
fn a_kind_of_aes_that_is_not_known_is_unsupported() {
    let (version, vendor, strength) = (0, 3, 4);
    for (place, value) in [
        (version, 0),
        (version, 3),
        (vendor, b'F'),
        (strength, 0),
        (strength, 4),
    ] {
        let mut sample = Sample::new("bsdtar-aes128.zip", "secret/text.txt");
        let field = sample.aes_field();
        sample.zip[field + place] = value;
        let unknown = [(
            "secret/text.txt".to_string(),
            SkipReason::UnsupportedEncryption,
        )];
        let error = refused(&sample.zip, options().password("secret"));
        assert_eq!(unsupported_entries(error), unknown, "{place} {value}");
        assert_eq!(encrypted_entries(refused(&sample.zip, options())).len(), 2);

        let temp = TempDir::new();
        let options = options().password("secret").skip_unreadable_entries(true);
        let report = try_unpack_zip(&sample.zip, &temp.join("out"), options).unwrap();
        assert_eq!(skipped(&report), unknown);
        assert_eq!(list(&temp.join("out/secret")), ["empty.txt", "small.txt"]);
    }
}

fn encrypted<'e>(method: u16, content: &'e [u8], extra: &'e [u8]) -> Zip {
    Zip::new().file("open", "open").entry(ZipEntry {
        path: b"locked",
        flags: 1,
        method,
        content,
        extra,
        ..ZipEntry::default()
    })
}

#[test]
fn an_entry_too_short_for_what_its_encryption_adds_is_damaged() {
    for (method, extra, added) in [
        (0, vec![], 12),
        (99, aes_extra(1, 0), 20),
        (99, aes_extra(2, 0), 24),
        (99, aes_extra(3, 0), 28),
    ] {
        for length in [1, added - 1] {
            let zip = encrypted(method, &vec![0; length], &extra).finish();
            let error = refused(&zip, options().password("secret"));
            assert!(matches!(error, Error::Damaged { .. }), "{error:?}");
            assert_eq!(encrypted_entries(refused(&zip, options())), ["locked"]);
        }
    }
}

#[test]
fn an_encrypted_entry_without_a_byte_is_an_empty_file() {
    for (method, extra) in [(0, vec![]), (8, vec![]), (99, aes_extra(3, 0))] {
        let zip = encrypted(method, b"", &extra).finish();
        let temp = TempDir::new();
        let options = options().password("any");
        try_unpack_zip(&zip, &temp.join("out"), options).unwrap();
        assert_eq!(list(&temp.join("out")), ["locked", "open"]);
        assert_eq!(fs::read(temp.join("out/locked")).unwrap(), b"");
    }
}

#[test]
fn an_encrypted_device_is_no_reason_to_ask_for_another_password() {
    let zip = Zip::new().entry(ZipEntry {
        path: b"device",
        host: UNIX,
        attributes: 0o060_644 << 16,
        flags: 1,
        content: &[0; 12],
        ..ZipEntry::default()
    });
    let temp = TempDir::new();
    let options = options().password("any");
    let report = try_unpack_zip(&zip.finish(), &temp.join("out"), options).unwrap();
    assert_eq!(
        skipped(&report),
        [("device".to_string(), SkipReason::Special)]
    );
}

#[test]
fn a_wrong_password_is_reported_before_what_is_not_supported() {
    let locked = |method| {
        let zip = encrypted(method, &[0; 100], b"").entry(ZipEntry {
            path: b"packed",
            method: 14,
            ..ZipEntry::default()
        });
        refused(&zip.finish(), options().password("wrong"))
    };
    assert_eq!(wrong_entries(locked(0)), ["locked"]);
    let unsupported =
        ["locked", "packed"].map(|name| (name.to_string(), SkipReason::UnsupportedMethod));
    assert_eq!(unsupported_entries(locked(14)), unsupported);
}

#[test]
fn a_password_changes_nothing_for_a_zip_without_encryption() {
    let unpack = |options: Options<'_>| -> (Report, Vec<String>) {
        let temp = TempDir::new();
        let report = unpack_zip(fixture("infozip.zip"), temp.join("out"), options).unwrap();
        (report, temp.list())
    };
    let (report, files) = unpack(options().password("any"));
    assert!(report.skipped().is_empty());
    assert_eq!(files, unpack(options()).1);
}

#[test]
fn the_app_can_stop_while_the_password_is_checked() {
    let calls_before_writing = |zip: &[u8], options: Options<'_>| {
        let temp = TempDir::new();
        let dest = temp.join("out");
        let calls = Cell::new(0);
        let options = options.skip_unreadable_entries(true).on_progress(|_| {
            calls.set(calls.get() + u32::from(!dest.exists()));
            ControlFlow::Continue(())
        });
        try_unpack_zip(zip, &dest, options).unwrap();
        calls.get()
    };
    let name = "7zip-zipcrypto.zip";
    let content_is_checked = with_a_wrong_check_byte(name, "secret/small.txt");
    for (zip, checks) in [
        (bytes("7zip-aes.zip"), 9),
        (bytes(name), 3),
        (content_is_checked, 3 + 3),
    ] {
        let without = calls_before_writing(&zip, options());
        let with = calls_before_writing(&zip, options().password("secret"));
        assert!(with >= without + checks, "{with} {without}");

        for calls in without..with {
            let options = options()
                .password("secret")
                .skip_unreadable_entries(true)
                .on_progress(stop_after(calls));
            assert!(matches!(refused(&zip, options), Error::Stopped));
        }
    }
}

#[test]
fn what_is_read_to_check_the_password_is_no_progress() {
    let zip = with_a_wrong_check_byte("7zip-zipcrypto.zip", "secret/small.txt");
    let zip = [vec![0; 200_000], zip].concat();
    let progress = |options: Options<'_>| {
        let temp = TempDir::new();
        let dest = temp.join("out");
        let (before_writing, last) = (Cell::new(0), Cell::new(0));
        let options = options.skip_unreadable_entries(true).on_progress(|read| {
            assert!(read >= last.replace(read));
            if !dest.exists() {
                before_writing.set(read);
            }
            ControlFlow::Continue(())
        });
        let zip = FewAtOnce {
            zip: Cursor::new(&zip),
            most: 100,
        };
        unpack_zip(zip, &dest, options).unwrap();
        (before_writing.get(), last.get())
    };
    let (without, _) = progress(options());
    let (with, last) = progress(options().password("secret"));
    assert_eq!(with, without);
    assert!(last >= with + 500, "{last} {with}");
}

#[test]
fn the_password_is_not_shown() {
    let options = options().password("horse battery");
    let shown = format!("{options:?}");
    assert!(
        !shown.contains("horse") && !shown.contains("104"),
        "{shown}"
    );
}
