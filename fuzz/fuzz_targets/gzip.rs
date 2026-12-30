#![no_main]

use justzip::fuzzing::gunzip;
use justzip::inspect_gz;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|archive: &[u8]| {
    let unpacked = gunzip(archive, |_| {});
    assert!(unpacked.is_err() || inspect_gz(archive).is_ok());
});
