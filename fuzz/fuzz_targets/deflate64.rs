#![no_main]

use justzip::fuzzing::inflate64;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: (u8, &[u8])| {
    let (size, stream) = input;
    let mut whole = Vec::new();
    let in_one = inflate64([stream].into_iter(), |bytes| whole.extend_from_slice(bytes));
    let mut joined = Vec::new();
    let pieces = stream.chunks(usize::from(size).max(1));
    let in_pieces = inflate64(pieces, |bytes| joined.extend_from_slice(bytes));
    assert_eq!(in_one.is_ok(), in_pieces.is_ok());
    assert!(in_one.is_err() || whole == joined);
});
