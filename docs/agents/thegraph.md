# thegraph build (justzip)

## What this project is

A pure-Rust library that unpacks tar, gzip and zip, with its own DEFLATE, CRC32 and cryptography for encrypted zips, and no external dependencies in the published crate. Creating archives is out of scope.

## References

| Source | Informs | Reached by | Binding |
|---|---|---|---|
| RFC 1951 (DEFLATE) and its errata | how it works | `curl -sL https://www.rfc-editor.org/rfc/rfc1951.txt`, errata at `https://www.rfc-editor.org/errata/rfc1951` (raw) | spec |
| RFC 1952 (gzip, CRC32) and its errata | how it works | `curl -sL https://www.rfc-editor.org/rfc/rfc1952.txt`, errata at `https://www.rfc-editor.org/errata/rfc1952` (raw) | spec |
| PKWARE APPNOTE (zip) | how it works | `curl -sL https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT` (raw) | spec |
| Info-ZIP `extrafld.txt` | how it works: extra fields APPNOTE names but does not lay out, such as `0x5455` | `curl -sL https://raw.githubusercontent.com/LuaDist/unzip/master/proginfo/extrafld.txt` (raw) | spec |
| WinZip AES specification, version 1.04 (AE-1 and AE-2) | how it works: encrypted zip entries, field `0x9901`. It does not give the byte order of the counter, and its page of coding tips is gone (404 on 2026-12-31) | `curl -sL https://www.winzip.com/en/support/aes-encryption/` (raw HTML) | spec |
| FIPS 197, update 1 (AES) | how it works | `curl -sL https://nvlpubs.nist.gov/nistpubs/FIPS/NIST.FIPS.197-upd1.pdf`, then `pdftotext -layout` | spec |
| NIST SP 800-38A, appendix F.1 (AES in ECB mode) | test vectors for AES, which update 1 of FIPS 197 no longer holds | `curl -sL https://nvlpubs.nist.gov/nistpubs/Legacy/SP/nistspecialpublication800-38a.pdf`, then `pdftotext -layout` | spec |
| RFC 3174 (SHA-1) and its errata | how it works, and test vectors in section 7.3 | `curl -sL https://www.rfc-editor.org/rfc/rfc3174.txt`, errata at `https://www.rfc-editor.org/errata/rfc3174` (raw) | spec |
| RFC 2104 (HMAC), RFC 2202 (its test vectors for SHA-1) and their errata | how it works | `curl -sL https://www.rfc-editor.org/rfc/rfc2104.txt` and `rfc2202.txt`, errata at `https://www.rfc-editor.org/errata/rfc2104` and `rfc2202` (raw) | spec |
| RFC 8018 (PBKDF2), RFC 6070 (its test vectors for HMAC-SHA1) and their errata | how it works | `curl -sL https://www.rfc-editor.org/rfc/rfc8018.txt` and `rfc6070.txt`, errata at `https://www.rfc-editor.org/errata/rfc8018` and `rfc6070` (raw) | spec |
| POSIX pax (ustar and pax formats) | how it works | `curl -sL https://pubs.opengroup.org/onlinepubs/9799919799/utilities/pax.html` (raw) | spec |
| GNU tar `doc/intern.texi`, `src/tar.h` | how it works: GNU extensions (long names, sparse files) | `curl -sL https://cgit.git.savannah.gnu.org/cgit/tar.git/plain/<path>` (raw) | spec for the GNU extensions |
| libarchive/libarchive | how it works: GNU tar extensions, real files that break the specs, safe extraction | `gh api`, source (raw) | example |
| madler/zlib | how it works: DEFLATE edge cases and speed | `gh api`, source (raw) | example |
| golang/go `archive/zip`, `archive/tar`, `compress/flate`, `compress/gzip` | how it works: readable implementations and test files | `gh api`, source under `src/` (raw) | example |
| zip-rs/zip2, composefs/tar-rs | how it works: Rust API, past vulnerabilities and their fixes | `gh api`, source, and advisories in rustsec/advisory-db under `crates/zip` and `crates/tar` (raw) | example |
| Frommi/miniz_oxide | how it works: DEFLATE in pure Rust | `gh api`, source (raw) | example |
| kihyun1998/justrdp, kihyun1998/justerm | where files go: crate layout, fuzzing, docs | `gh api`, the real file tree (raw) | example |

- Read the source itself, never a summary: a summary can drop a function body.
- Where a spec and an implementation disagree, follow the spec, read with its errata. Where a real file forces a departure, record the reason and that file.
- Other implementations are read to understand behaviour. No code is copied from them.
