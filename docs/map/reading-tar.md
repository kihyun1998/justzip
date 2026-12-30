# Reading gzip and tar

`src/gzip.rs` joins the members of a gz file. `src/tar.rs` and `src/tar/` turn a tar into entries.

## gzip

- Zeros after the last member are ignored, since tapes and some tools pad files with them. Anything else there is damage: RFC 1952 has members follow each other with nothing in between.
- A gz file holds a tar when its content starts with a tar header whose checksum is right. The file's name does not count. An empty tar has no header, only zeros, so it counts as a file.
- A file name over 64 KiB in the header is refused, because it is held in memory.

## The end of a tar

- A tar that ends without its two blocks of zeros is accepted, as GNU tar and Go do. Go's test files `ustar-file-reg.tar`, `nil-uid.tar` and `pax-pos-size-file.tar` are such archives. A plain tar that was cut exactly between two entries therefore cannot be told from a whole one. In a tar.gz the gzip checksum catches it.
- One block of zeros followed by something else is damage, as in Go. Stopping there would lose the entries after it in silence.

## Formats

| Case | What we do | Ground |
|---|---|---|
| Map of a sparse file, pax version 1.0 | The numbers are decimal | GNU tar's code; its manual says octal |
| Hard link that records a size | In the pax format, data follows. Otherwise the next block decides: a header or zeros mean no data | POSIX pax; older writers record the size of the target and store nothing, which libarchive also handles |
| Checksum summed over signed bytes | Accepted | Old writers did this |
| Sparse file of `star`, or of an unknown GNU version | Refused as unsupported | Unpacking it as a plain file would give wrong content |
| Name that is not UTF-8 | Passed on as bytes | The `tar.exe` of Windows writes ustar names in the system's code page. `tests/fixtures/bsdtar-ustar.tar.gz` has a name in CP949 |

Long names, extended headers and sparse maps are held in memory. All that belongs to one entry is limited to 8 MiB together, so that headers in a row do not add up. A sparse map in a global header is dropped, since it could fit one file only.

An entry of a type we do not know is skipped and reported. POSIX pax says to extract it as a regular file if the type has data. We do not, because the types in use that we skip are not files of their own: `M` is a part of a file split over volumes, and `A` is a Solaris access list.

## Sample archives

`tests/fixtures/make.sh` makes them with GNU tar, gzip, Python, 7-Zip and the `tar.exe` of Windows. The pax samples differ from run to run in the times and process numbers these tools write.
