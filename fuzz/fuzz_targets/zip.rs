#![no_main]

use std::io::Cursor;

use justzip::fuzzing::checksum_and_size;
use justzip::unpack_zip;
use justzip_fuzz::check_unpacking;
use libfuzzer_sys::fuzz_target;

const METHODS: [u16; 5] = [0, 8, 9, 14, 99];
const HOSTS: [u8; 3] = [0, 3, 19];
const MODES: [u32; 6] = [0, 0o100_644, 0o120_777, 0o040_755, 0o010_644, 0o060_600];
const FLAGS: u16 = 1 | 1 << 6 | 1 << 11;

struct Entry<'a> {
    host: u8,
    flags: u16,
    method: u16,
    mode: u32,
    path: &'a [u8],
    content: &'a [u8],
    extra: &'a [u8],
}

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
    Entry {
        host: HOSTS[usize::from(host) % HOSTS.len()],
        flags: flags & FLAGS,
        method: METHODS[usize::from(method) % METHODS.len()],
        mode: MODES[usize::from(mode) % MODES.len()],
        path: &path[..path.len().min(0xffff)],
        content,
        extra: &extra[..extra.len().min(0xffff)],
    }
}

fn zip_of<'a>(entries: impl Iterator<Item = Entry<'a>>) -> Vec<u8> {
    let (mut data, mut directory, mut count) = (Vec::new(), Vec::new(), 0u16);
    for entry in entries {
        let offset = data.len() as u32;
        let (checksum, size) = checksum_and_size(entry.method, entry.content);
        let mut common = Vec::new();
        common.extend(entry.flags.to_le_bytes());
        common.extend(entry.method.to_le_bytes());
        common.extend([0; 4]);
        common.extend(checksum.to_le_bytes());
        common.extend((entry.content.len() as u32).to_le_bytes());
        common.extend(size.to_le_bytes());
        common.extend((entry.path.len() as u16).to_le_bytes());

        data.extend(b"PK\x03\x04\x14\0");
        data.extend(&common);
        data.extend([0; 2]);
        data.extend(entry.path);
        data.extend(entry.content);

        directory.extend(b"PK\x01\x02\x14");
        directory.extend([entry.host, 20, 0]);
        directory.extend(&common);
        directory.extend((entry.extra.len() as u16).to_le_bytes());
        directory.extend([0; 6]);
        directory.extend((entry.mode << 16).to_le_bytes());
        directory.extend(offset.to_le_bytes());
        directory.extend(entry.path);
        directory.extend(entry.extra);
        count = count.wrapping_add(1);
    }
    let (size, offset) = (directory.len() as u32, data.len() as u32);
    data.extend(directory);
    data.extend(b"PK\x05\x06\0\0\0\0");
    data.extend(count.to_le_bytes());
    data.extend(count.to_le_bytes());
    data.extend(size.to_le_bytes());
    data.extend(offset.to_le_bytes());
    data.extend([0; 2]);
    data
}
