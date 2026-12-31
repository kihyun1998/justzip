#![no_main]

use justzip::fuzzing::inflate64;
use justzip_fuzz::check_decoding;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: (u8, &[u8])| {
    check_decoding(input, |pieces, output| inflate64(pieces, output));
});
