# Reading zip

`src/zip.rs` turns a zip into entries. `src/zip/directory.rs` reads its central directory and `src/zip/extra.rs` the extra fields. The specification is PKWARE's APPNOTE; the extra fields of other makers are in `extrafld.txt` of Info-ZIP.

## What is trusted

- Only the central directory counts. Of a local header we read the signature and the two lengths that lead to the content. The two can differ, and a program that checks one and unpacks the other can be led past its checks.
- All entries are read and checked before the destination is made, each as it is read: paths, the number of files, folders with content, content that lies past the end of the archive, and methods that we cannot read.
- `max_files` bounds the memory the list of entries takes. For that, an entry for the top folder counts from the second one on, and a stored name over 4,096 bytes is refused before it is decoded. When the number was checked only after the whole directory was read, 400,000 names in 18.8 MB took 69.5 MB with a limit of 10 (measured 2026-12-30).
- A declared size reserves no memory and is not held against the app's limit. What is written counts. Entries can overlap, so that a small archive declares the same bytes many times; that ends at the limit too.
- An entry ends as damaged where its checksum or its size is not the recorded one.

## Finding the directory

- The end record is searched backwards in the last 65,557 bytes. The first one whose comment fits in what follows it is taken, so data after the zip does no harm.
- A zip64 end record is used wherever a locator is in front of the end record. Its recorded place is tried first, then the place right in front of the locator, for a zip with other data before it.
- Other data can come before a zip, such as a program that unpacks it. Offsets then count from the start of the zip or of the file. The end of the directory and its size tell which, unless a header is at the recorded offset as it is, as in Go.
- The number of entries in the plain end record has 16 bits. It is compared with the low 16 bits of the count.
- A split zip and a zip whose directory is encrypted are refused as unsupported.

## Sizes over 4 GiB

A size of 32 bits is compared with the low 32 bits of what came out. Some programs record only those instead of a zip64 field. A size from a zip64 field has to match whole. An entry of 4,794,967,419 bytes, recorded as 500,000,123, unpacked with the right checksum (2026-12-30).

This does not cover a zip whose compressed content is over 4 GiB and recorded in the same way. Where that content ends is then unknown.

## Entries that cannot be unpacked

| What the entry has | Reason given |
|---|---|
| Flag bit 6 | `UnsupportedEncryption`: PKWARE's strong encryption |
| A method other than 0, 8 and 9, encrypted or not | `UnsupportedMethod`: no password would help |
| Method 99, WinZip's AES | Judged by the method in its extra field 0x9901 |
| Flag bit 0 and a method we have | `PasswordRequired` |

If both kinds are in one zip, the run fails with `PasswordRequired`. A folder has no content, so none of this applies to one.

## Names

A name is taken from the first of these that applies:

1. Info-ZIP's Unicode Path field (0x7075), if its checksum is that of the stored name and it is valid UTF-8. 7-Zip writes it.
2. The stored bytes, if they are valid UTF-8. Info-ZIP 3.0 on Linux writes such names without the flag for UTF-8 (bit 11), so the flag adds nothing.
3. The app's decoder.
4. Code page 437, which APPNOTE names as the original encoding. The table is `CP437.TXT` of the Unicode Consortium.

Measured on Windows with CP949 as its code page: Explorer, 7-Zip 26.03 and `tar.exe` write Korean names in CP949 without the flag. Only 7-Zip adds the Unicode Path field.

The target of a link goes through steps 2 to 4. A target longer than any path is not decoded, since only its start is read.

`\` in a name is treated as in a tar: it becomes `_` on Windows and stays elsewhere. APPNOTE asks for `/`. `Compress-Archive` of Windows PowerShell 5.1 writes `\` between folders all the same, so its zips unpack without their folders. 7-Zip and `tar.exe` make the folders (measured 2026-12-30).

## Kinds of entries

- A name that ends in `/` is a folder. Otherwise the Unix mode decides, if the entry was made on Unix or macOS (host 3 or 19). Without one, the folder bit of MS-DOS on an empty entry makes a folder.
- A file whose content takes no bytes in the archive is empty, whatever its method: APPNOTE 4.3.8 forbids content for empty files. 7-Zip 26.03 refuses such an entry; Python and `tar.exe` accept it.
- A folder may have compressed content that unpacks to nothing. Anything more is damage.
- A pipe is unpacked as a regular file, because Info-ZIP marks what it reads from a pipe that way. libarchive does the same.
- Devices and sockets are skipped and reported.

## Times

The first of these that the central directory has: NTFS (0x000a), extended timestamp (0x5455), Info-ZIP's older field (0x5855), PKWARE's Unix field (0x000d), and the MS-DOS time.

The MS-DOS time is local and names no zone. The standard library does not know the local zone, so we read it as UTC, as Go does. Explorer writes no other time: its file times are off by the offset of the zone the zip was made in, nine hours in Korea (measured 2026-12-30).

## Sample archives

`tests/fixtures/make.sh` makes them with Info-ZIP, Python, 7-Zip, and the `tar.exe` and Explorer of Windows. It has to run on a Windows whose code page is CP949. `bsdtar.zip` lacks `hello.txt`: `tar.exe` refused its hard-linked data.
