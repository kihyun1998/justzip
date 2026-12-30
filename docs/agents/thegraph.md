# thegraph build (justzip)

## What this project is

A pure-Rust library that unpacks tar, gzip and zip, with its own DEFLATE and CRC32 and no external dependencies in the published crate. Creating archives is out of scope.

## References

| Source | Informs | Reached by | Binding |
|---|---|---|---|
| RFC 1951 (DEFLATE) and its errata | how it works | `curl -sL https://www.rfc-editor.org/rfc/rfc1951.txt`, errata at `https://www.rfc-editor.org/errata/rfc1951` (raw) | spec |
| RFC 1952 (gzip, CRC32) and its errata | how it works | `curl -sL https://www.rfc-editor.org/rfc/rfc1952.txt`, errata at `https://www.rfc-editor.org/errata/rfc1952` (raw) | spec |
| PKWARE APPNOTE (zip) | how it works | `curl -sL https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT` (raw) | spec |
| Info-ZIP `extrafld.txt` | how it works: extra fields APPNOTE names but does not lay out, such as `0x5455` | `curl -sL https://raw.githubusercontent.com/LuaDist/unzip/master/proginfo/extrafld.txt` (raw) | spec |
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
