#![no_main]

use justzip::unpack_tar;
use justzip_fuzz::check_unpacking;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: (bool, &[u8])| {
    let (keep, tar) = input;
    let mut tar = tar.to_vec();
    tar.chunks_exact_mut(512)
        .filter(|block| &block[257..262] == b"ustar")
        .for_each(correct_checksum);
    check_unpacking(keep, |dest, options| unpack_tar(&tar[..], dest, options));
});

fn correct_checksum(block: &mut [u8]) {
    block[148..156].fill(b' ');
    let sum: u32 = block.iter().map(|&byte| u32::from(byte)).sum();
    block[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
}
