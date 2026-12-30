# DEFLATE and Deflate64

`src/deflate.rs` decodes RFC 1951 and Deflate64, and `src/crc32.rs` computes the CRC-32 of RFC 1952.

## Design

- The decoder takes input in pieces of any size and keeps its state between them. It holds the input's bits in a 64-bit value.
- Output goes to a buffer of 128 KiB, or 256 KiB for Deflate64. 32 KiB or 64 KiB of it is the window that matches refer to. Memory use therefore does not depend on the input.
- A code is looked up in a table of two levels. A table entry packs the number of bits the code takes (low seven bits, with a mark for an invalid code above them), the number of extra bits after it (next byte) and a value (top half): a literal, a base length or distance, or where the second-level table starts.
- CRC-32 takes eight bytes at a time from eight tables, which are computed at compile time.

## Deflate64

Method 9 of a zip. PKWARE's APPNOTE names it ("Enhanced Deflating") without describing its format, so what follows rests on 7-Zip: we read what it writes, and it reads a stream we made by hand with the longest codes, lengths and distances.

- The window is 64 KiB. Distance codes 30 and 31 exist, with the bases 32,769 and 49,153 and 14 extra bits.
- Length code 285 has the base 3 and 16 extra bits, so a match can be 65,538 bytes long.
- A match can take 60 bits, and the decoder is sure of 56 at a time. It therefore takes the length first, keeps it, and reads on before the distance. DEFLATE needs 48 at most, so its loop is compiled without that step.

## Where the specification leaves room

- RFC 1951 lets a block declare 31 or 32 distance codes. zlib and Go refuse the block. We follow the RFC, and refuse distance codes 30 and 31 only where the data uses one.
- RFC 1951, section 3.2.7, lets a block have a distance code of one symbol, one bit long, or of none. We accept the same of the literal/length code, as zlib does. Any other incomplete code is damage.
- Errata 7764 and 8429 of RFC 1951 were read. Extra bits are stored with the least significant bit first.

## Checked against zlib

On 2026-12-30 a program outside the repository compared the decoder with C zlib (libz-sys 1.1.33) for 60 seconds. It made 11,881 streams at levels 0 to 9, 1.2 GB unpacked, and all came out as the original. It also flipped 1 to 3 bits in them, 237,620 times. zlib accepted 112,648 of those, and our output was the same each time. One stream was accepted by us alone. In a second run, with 31 and 32 distance codes refused as in zlib, none was (328,700 damaged streams), so that rule was the difference.

## Checked against 7-Zip and Explorer

On 2026-12-30 two zips that 7-Zip 26.03 made of a Rust toolchain with Deflate64, at levels 1 and 9, came out as the originals (110 files, 445 MB each). So did a file of 2.2 billion bytes that Windows Explorer had zipped. Explorer chose Deflate64 for it.
