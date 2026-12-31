#![no_main]

use std::io::Cursor;

use justzip::fuzzing::{checksum_and_size, encrypt};
use justzip::unpack_zip;
use justzip_fuzz::{Entry, check_unpacking, zip_of};
use libfuzzer_sys::fuzz_target;

const METHODS: [u16; 3] = [0, 8, 9];
const MODES: [u32; 2] = [0o100_644, 0o120_777];
const UNIX: u8 = 3;
const AES: u16 = 99;
const PASSWORD: &[u8] = b"secret";

struct Fields<'a> {
    strength: u8,
    has_checksum: bool,
    method: u16,
    mode: u32,
    fits: bool,
    flip: Option<(u16, u8)>,
    path: &'a [u8],
    content: &'a [u8],
}

const LAST: Fields<'_> = Fields {
    strength: 0,
    has_checksum: true,
    method: 0,
    mode: MODES[0],
    fits: true,
    flip: None,
    path: b"last",
    content: b"",
};

type Input<'a> = (
    (u8, bool, u8, bool),
    (bool, Option<(u16, u8)>),
    &'a [u8],
    &'a [u8],
);

fuzz_target!(|input: (bool, bool, Vec<Input<'_>>)| {
    let (keep, skip, entries) = input;
    let entries: Vec<_> = entries.into_iter().map(fields).collect();
    let unpacks = |zip| {
        check_unpacking(keep, |dest, options| {
            let options = options.skip_unreadable_entries(skip).password(PASSWORD);
            unpack_zip(Cursor::new(zip), dest, options)
        })
    };
    let unpacked = unpacks(zip_of(entries.iter().map(encrypted).chain([plain(&LAST)])));
    if entries
        .iter()
        .all(|entry| entry.fits && entry.flip.is_none())
    {
        let plain = zip_of(entries.iter().chain([&LAST]).map(plain));
        assert_eq!(unpacked, unpacks(plain));
    }
});

fn fields<'a>(
    ((strength, has_checksum, method, is_link), (fits, flip), path, content): Input<'a>,
) -> Fields<'a> {
    Fields {
        strength: strength % 4,
        has_checksum,
        method: METHODS[usize::from(method) % METHODS.len()],
        mode: MODES[usize::from(is_link)],
        fits,
        flip,
        path: &path[..path.len().min(0xffff)],
        content,
    }
}

fn plain<'a>(fields: &Fields<'a>) -> Entry<'a> {
    let (checksum, size) = checksum_and_size(fields.method, fields.content);
    Entry {
        host: UNIX,
        flags: 0,
        method: fields.method,
        mode: fields.mode,
        path: fields.path,
        content: fields.content.into(),
        extra: Vec::new().into(),
        checksum,
        size,
    }
}

fn encrypted<'a>(fields: &Fields<'a>) -> Entry<'a> {
    let plain = plain(fields);
    let password = if fields.fits { PASSWORD } else { b"other" };
    let check_byte = (plain.checksum >> 24) as u8;
    let mut content = encrypt(fields.strength, password, check_byte, fields.content);
    if let Some((place, bits)) = fields.flip {
        let place = usize::from(place) % content.len();
        content[place] ^= bits;
    }
    let entry = Entry {
        flags: 1,
        content: content.into(),
        ..plain
    };
    if fields.strength == 0 {
        return entry;
    }
    let version = if fields.has_checksum { 1 } else { 2 };
    let [low, high] = entry.method.to_le_bytes();
    let extra = [
        0x01,
        0x99,
        7,
        0,
        version,
        0,
        b'A',
        b'E',
        fields.strength,
        low,
        high,
    ];
    Entry {
        method: AES,
        extra: extra.to_vec().into(),
        checksum: if fields.has_checksum {
            entry.checksum
        } else {
            0
        },
        ..entry
    }
}
