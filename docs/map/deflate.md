# DEFLATE

`src/deflate.rs` decodes RFC 1951, and `src/crc32.rs` computes the CRC-32 of RFC 1952.

## Design

- The decoder takes input in pieces of any size and keeps its state between them. It holds the input's bits in a 64-bit value.
- Output goes to a buffer of 128 KiB. 32 KiB of it is the window that matches refer to. Memory use therefore does not depend on the input.
- A code is looked up in a table of two levels. A table entry packs the number of bits the code takes (low byte), the number of extra bits after it (next byte) and a value (top half): a literal, a base length or distance, or where the second-level table starts.
- CRC-32 takes eight bytes at a time from eight tables, which are computed at compile time.

## Where the specification leaves room

- RFC 1951 lets a block declare 31 or 32 distance codes. zlib and Go refuse the block. We follow the RFC, and refuse distance codes 30 and 31 only where the data uses one.
- RFC 1951, section 3.2.7, lets a block have a distance code of one symbol, one bit long, or of none. We accept the same of the literal/length code, as zlib does. Any other incomplete code is damage.
- Errata 7764 and 8429 of RFC 1951 were read. Extra bits are stored with the least significant bit first.

## Checked against zlib

On 2026-12-30 a program outside the repository compared the decoder with C zlib (libz-sys 1.1.33) for 60 seconds. It made 11,881 streams at levels 0 to 9, 1.2 GB unpacked, and all came out as the original. It also flipped 1 to 3 bits in them, 237,620 times. zlib accepted 112,648 of those, and our output was the same each time. One stream was accepted by us alone. In a second run, with 31 and 32 distance codes refused as in zlib, none was (328,700 damaged streams), so that rule was the difference.
