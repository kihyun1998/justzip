# Reading zip

`src/zip.rs` turns a zip into entries. `src/zip/directory.rs` reads its central directory, `src/zip/extra.rs` the extra fields, and `src/zip/encryption.rs` decrypts. The specification is PKWARE's APPNOTE; the extra fields of other makers are in `extrafld.txt` of Info-ZIP, and the AES encryption is specified by WinZip.

## What is trusted

- Only the central directory counts. Of a local header we read the signature and the two lengths that lead to the content, and for ZipCrypto the three fields that hold the check byte (see *Encrypted entries*). The two can differ, and a program that checks one and unpacks the other can be led past its checks.
- All entries are read and checked before the destination is made, each as it is read: paths, the number of files, folders with content, content that lies past the end of the archive, and methods that we cannot read. The password is checked after that, still before the destination is made.
- `max_files` bounds the memory the list of entries takes. For that, an entry for the top folder counts from the second one on, and a stored name over 4,096 bytes is refused before it is decoded. When the number was checked only after the whole directory was read, 400,000 names in 18.8 MB took 69.5 MB with a limit of 10 (measured 2026-12-30).
- A declared size reserves no memory and is not held against the app's limit. What is written counts. Entries can overlap, so that a small archive declares the same bytes many times; that ends at the limit too.
- An entry whose checksum or size is not the recorded one fails the run. The error is `Damaged`, and for an encrypted entry the one named under *Encrypted entries*, which also has the one case where the entry is skipped instead.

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
| Flag bit 0 and a method we have, and the app gave no password | `PasswordRequired` |
| WinZip's AES with a version other than 1 and 2, a vendor other than `AE` or a strength other than 1 to 3 | `PasswordRequired` without a password, `UnsupportedEncryption` with one |
| Encryption we have, and the password does not fit | `WrongPassword` |

If a zip has several of these, `PasswordRequired` or `WrongPassword` is reported first, and the unsupported entries once the password fits. A folder has no content, so none of this applies to one.

## Encrypted entries

ZipCrypto (APPNOTE 6.1) puts a header of 12 bytes in front of the content. WinZip's AES, versions AE-1 and AE-2, puts a salt and a check value of 2 bytes in front and an authentication code of 10 bytes behind.

### Is the password right

The password is checked against every encrypted entry before the destination is made. A wrong one passes by chance, for 1 entry in 256 with ZipCrypto and 1 in 65,536 with AES. What is wrong with the content after that has two possible causes, so the error names both (`Error::WrongPasswordOrDamaged`).

- The check byte of ZipCrypto is the last byte of the header. APPNOTE 6.1.6 compares it with the high byte of the CRC. Where flag bit 3 is set, which says that the CRC follows the content, `tar.exe` and Info-ZIP take the high byte of the MS-DOS time instead (`bsdtar-zipcrypt.zip` and `infozip-zipcrypto.zip` in `tests/fixtures`). 7-Zip 26.03 does not set the bit and takes the CRC. So bit 3 decides which one we compare with, and in this we depart from APPNOTE.
- The flags, the time and the CRC for this come from the local header. `tests/fixtures/infozip-zipcloak.zip` was written as a stream and encrypted afterwards with `zipcloak`. Its check bytes are 0, as is the CRC in its local headers, while the central directory has the real CRC. With the values of the central directory the right password would be refused. A forged local header can change only whether a password seems to fit. The content is still held to the checksum and size of the central directory.
- For AES the check value is the end of what PBKDF2 derives. The blocks of PBKDF2 do not depend on each other, so the check derives only the last one: half of the work for a key of 128 bits, a third for 192 and a quarter for 256.
- With `skip_unreadable_entries`, a password that fits no encrypted entry still fails the run. An entry with a method we do not have does not count here, since its content is never read.
- With that option, and where the password failed at least one entry, the content of each ZipCrypto entry that passed is unpacked before the destination is made, without writing it, and held to its checksum and size. Where that fails, the entry is skipped as `WrongPassword`, also if it is in fact damaged. Otherwise one entry that passes by chance would end the whole run, which happens for at least one of 200 entries in 54% of the cases, and of 400 in 79% (computed from 1 in 256). A zip with 400 entries for each of two passwords failed with both of them before this was added, and unpacks with both now (measured 2026-12-31).
- An empty entry has no content to compare, so it does not count as one the password fits. When it did, 8 of 2,000 wrong passwords ended in success with one empty file (measured 2026-12-31). The price is that a password which only empty files have fails the run. Where the password fits another entry, an empty file that passed is unpacked, since its content is right with any password.
- What this unpacks is held against `max_bytes`, for all entries together and apart from what is written later, because an entry can unpack to far more than it stores. Content that turns out to be wrong counts, and so does the target of a link. So a run can end with `LimitReached` although the files alone would just have fitted.
- It reads and decodes that content a second time: with 40 MB of stored files, a run took 0.74 s instead of 0.42 s (measured 2026-12-31, medians of 5 runs, i7-14700K, Windows).
- The check costs one block, 0.5 ms for each AES entry. For 10,000 files of 100 bytes it took 4.8 s with AES-256 and 0.02 s with ZipCrypto. The app's callback runs after each entry, so the app can stop meanwhile. Each entry counts towards `max_files`, so that bounds how long an archive can make the check last. Unpacking then derives all blocks: 200 files of 100 bytes took 0.69 s as a whole with AES-256, 0.48 s with AES-128 and 0.11 s without encryption (measured 2026-12-31, medians of 3 to 5 runs, i7-14700K, Windows).
- What is read for these checks does not count as progress. Input is read in pieces of up to 64 KiB, so with 1,000 encrypted files of 10 KB the number would stand at 94% of the zip's length before anything was written. It stands at 1.6%, as without encryption, from reading the directory (measured 2026-12-31).

### Content

- The counter of AES in CTR mode starts at 1 and is little-endian. The WinZip specification does not say so. We read it in libarchive and in the crate zip, and the samples of 7-Zip and `tar.exe` unpack to the originals with it.
- The authentication code covers the encrypted bytes, also those behind the end of the DEFLATE data, so they are read to the end. It is compared after the entry was written, because the content is not held in memory. A file is removed where the code does not match, and a link is only made after it did.
- The code does not cover the names, times and sizes of the central directory.
- AE-1 has a CRC, and it is checked. AE-2 has none: the field should be 0, and is not read.

### Odd entries

- An encrypted entry that takes no bytes in the archive is an empty file. WinZip's specification asks for the salt and the codes even for an empty file. We accept an entry without them, since there is no content that could be wrong. Where they are present, they are checked.
- Any other entry that is too short for what its encryption adds is damaged, and the run fails before anything is written.
- The target of an encrypted link is encrypted like the content of a file.
- Devices are skipped as such, and the password is not checked against them.

### What is not protected

- The tables of AES are read at places that depend on the key. The time this takes can tell another program on the same machine something about the key.
- The password and the keys stay in memory after the run until that memory is used again. Without `unsafe` or a dependency they cannot be wiped reliably.

## Names

A name is taken from the first of these that applies:

1. Info-ZIP's Unicode Path field (0x7075), if its checksum is that of the stored name and it is valid UTF-8. 7-Zip writes it.
2. The stored bytes, if they are valid UTF-8. Info-ZIP 3.0 on Linux writes such names without the flag for UTF-8 (bit 11), so the flag adds nothing.
3. The app's decoder.
4. Code page 437, which APPNOTE names as the original encoding. The table is `CP437.TXT` of the Unicode Consortium.

Measured on Windows with CP949 as its code page: Explorer, 7-Zip 26.03 and `tar.exe` write Korean names in CP949 without the flag. Only 7-Zip adds the Unicode Path field.

The target of a link goes through steps 2 to 4. A target longer than any path is not decoded, since only its start is read.

### `\` between folders

APPNOTE 4.4.17.1 asks for `/` between folders. `Compress-Archive` of Windows PowerShell 5.1 writes `\` all the same, and an empty folder as `top\empty\` without the folder bit. `tests/fixtures/powershell-5.1.zip` is such a file. Read by the letter of APPNOTE, it unpacks without its folders; 7-Zip and `tar.exe` make them (measured 2026-12-30). So we depart from APPNOTE:

- `\` is read as `/` where the entry was made on MS-DOS or Windows (host 0) and its name has no `/`. libarchive has the same two conditions. Anything else keeps its `\`, which is then treated as in a tar.
- This happens before the path is checked, so `..\evil` fails the run on every system, and before a slash at the end makes a folder.
- It applies to the name as text, after steps 1 to 3. In the stored bytes, 0x5C can be the second half of a character: `ソ` is 83 5C in Shift-JIS.
- For the same reason it does not apply to step 4. Without a decoder, code page 437 is a guess, and 0x5C may be half of a character. Read as `/`, it would make a folder of the file `ソ`, and a folder with content fails the whole run. The names in PowerShell's sample are UTF-8, so nothing is lost for them.

## Kinds of entries

- A name that ends in `/` is a folder, whether as stored or as read. Otherwise the Unix mode decides, if the entry was made on Unix or macOS (host 3 or 19). Without one, the folder bit of MS-DOS on an empty entry makes a folder.
- A file whose content takes no bytes in the archive is empty, whatever its method: APPNOTE 4.3.8 forbids content for empty files. 7-Zip 26.03 refuses such an entry; Python and `tar.exe` accept it.
- A folder may have compressed content that unpacks to nothing. Anything more is damage.
- A pipe is unpacked as a regular file, because Info-ZIP marks what it reads from a pipe that way. libarchive does the same.
- Devices and sockets are skipped and reported.

## Times

The first of these that the central directory has: NTFS (0x000a), extended timestamp (0x5455), Info-ZIP's older field (0x5855), PKWARE's Unix field (0x000d), and the MS-DOS time.

The MS-DOS time is local and names no zone, and Explorer and `Compress-Archive` write no other. The standard library does not know the local zone, so the app can say which moment is meant (`Options::read_local_times`). Without that we read the time as UTC, as Go does, and it is off by the offset of the zone the zip was made in, nine hours in Korea (measured 2026-12-30).

The app is asked for each time and not for one offset, because a zone with daylight saving time has two of them in a year. It gets the fields of the date, which `with_ymd_and_hms` of the crate chrono takes as they are, and returns a `SystemTime`, so that the sign of an offset cannot be mistaken. `LocalTime::as_utc` is there for an app that has only an offset, since the standard library cannot turn a date into a `SystemTime`.

## Sample archives

`tests/fixtures/make.sh` makes them with Info-ZIP, Python, 7-Zip, and the `tar.exe`, Explorer and Windows PowerShell 5.1 of Windows. It has to run on a Windows whose code page is CP949 and whose time zone is that of Korea. `bsdtar.zip` lacks `hello.txt`: `tar.exe` refused its hard-linked data. The password of the encrypted samples is `secret`; `7zip-two-passwords.zip` has `first` for one entry and `second` for the other.
