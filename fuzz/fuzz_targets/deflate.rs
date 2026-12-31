#![no_main]

use justzip::fuzzing::inflate;
use justzip_fuzz::check_decoding;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: (u8, &[u8])| {
    check_decoding(input, |pieces, output| inflate(pieces, output));
});
