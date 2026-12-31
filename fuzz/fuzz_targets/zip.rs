#![no_main]

use std::io::Cursor;

use justzip::fuzzing::checksum_and_size;
use justzip::unpack_zip;
use justzip_fuzz::{Entry, check_unpacking, zip_of};
use libfuzzer_sys::fuzz_target;

const METHODS: [u16; 5] = [0, 8, 9, 14, 99];
const HOSTS: [u8; 3] = [0, 3, 19];
const MODES: [u32; 6] = [0, 0o100_644, 0o120_777, 0o040_755, 0o010_644, 0o060_600];
const FLAGS: u16 = 1 | 1 << 6 | 1 << 11;

type Fields<'a> = (u8, u16, u8, u8, &'a [u8], &'a [u8], &'a [u8]);

fuzz_target!(|input: (bool, bool, Result<&[u8], Vec<Fields<'_>>>)| {
    let (keep, skip, archive) = input;
    let zip = match archive {
        Ok(bytes) => bytes.to_vec(),
        Err(entries) => zip_of(entries.into_iter().map(entry)),
    };
    check_unpacking(keep, |dest, options| {
        unpack_zip(
            Cursor::new(zip),
            dest,
            options.skip_unreadable_entries(skip),
        )
    });
});

fn entry((host, flags, method, mode, path, content, extra): Fields<'_>) -> Entry<'_> {
    let method = METHODS[usize::from(method) % METHODS.len()];
    let (checksum, size) = checksum_and_size(method, content);
    Entry {
        host: HOSTS[usize::from(host) % HOSTS.len()],
        flags: flags & FLAGS,
        method,
        mode: MODES[usize::from(mode) % MODES.len()],
        path: &path[..path.len().min(0xffff)],
        content: content.into(),
        extra: extra[..extra.len().min(0xffff)].into(),
        checksum,
        size,
    }
}
