# Writing safely

`src/destination.rs` writes entries below a new folder. `src/destination/file.rs` holds the file being written, `src/destination/system.rs` the calls to the operating system, and `src/name.rs` turns their names into names the system can store. The archive is not trusted. Other programs that change the destination during a run are out of scope.

## Paths

- An entry's path is resolved as text first: `..` takes back the name before it, and a path that goes above the destination fails the run.
- Paths that start with `/`, a drive (`C:/`) or a server (`\\\\server`) fail on every system, so an archive behaves the same everywhere. `a:b.txt` names no drive and is an ordinary name outside Windows.
- The folder an entry goes into is then walked on the disk, one name at a time, and every link on the way is followed by our own code. What is opened for writing never passes through a link. A file is opened only if nothing exists there.
- A path over 4,096 bytes fails the run as unsupported. Linux takes no longer one (`PATH_MAX`). The report keeps the name of every skipped entry, and without this limit a tar.gz of 8.9 KB took 2 GB of memory: 256 devices with one name of 8 MiB from a global header (measured 2026-12-30). `max_files` times this length bounds the names now.

## Links

- A link whose target is over 4,096 bytes is skipped as refused before it is followed. Following a target of 256 KiB took 3 seconds on Windows, during which the app could not stop the run.
- On Linux and macOS a link keeps the text the archive has, unless macOS cannot store it because it is not UTF-8. On Windows it is written anew with `\` and with the names as they were changed, so `./a` becomes `a`.
- A link is made right away, if where it leads is inside the destination at that moment. Later entries can change that: a folder can replace a link that another link goes through. All links are therefore checked again at the end, also when completed files are kept after a failure. Those that lead outside are removed and reported.
- A link that was refused is remembered. A link that leads to it counts as leading outside too.
- Linux and macOS take `..` from the folder that was reached. Windows takes back the name before it in the text of the link. With `way -> deep/er`, the link `way/../../x` stays inside on Linux and leaves on Windows. On Windows a link has to pass both readings.
- Windows tells links to files and links to folders apart. The kind is corrected at the end, when all targets exist.
- A hard link to a symbolic link is made as a second symbolic link with the same target text, and is checked in its new place.

## Entries with the same name

- The later entry wins, as in other tools. It is written beside the earlier one under a spare name and takes its place once it is complete, so an entry that is skipped or cut short does not cost the earlier one.
- Two different names that the file system takes for one (`A.txt` and `a.txt` on Windows and macOS, or a name that was changed) are not the same entry. The first is kept and the second is skipped and reported.
- Neither are two entries whose stored names differ and are read as one text. A decoder that puts U+FFFD in for what it cannot read does that. If they counted as one entry, the later file would replace the earlier one without a word. The rule covers every way to one text: the decoder, code page 437, and `\` read as `/`. `a` and `./a` are still one name.
- A hard link to an entry that was skipped for this is skipped too. By its text it would lead to the file that was kept, and get the wrong content.
- For this the stored name is held beside the text wherever the two differ. For 100,000 files with names of 42 bytes, of which 20 are Korean in CP949, a run took 48.5 MB of heap at its peak instead of 35.9 MB. With names that need no decoder it took 36.5 MB instead of 31.7 MB (measured 2026-12-31, Linux). A stored name over 4,096 bytes is refused even if its text is short, so `max_files` still bounds the memory.

## Names

- Windows: characters it forbids become `_`, a final dot or space becomes `_`, and a device name gets `_` in front. The rules are those of Microsoft's "Naming Files, Paths, and Namespaces", plus `CONIN$` and `CONOUT$`, which Go also reserves. Link targets are changed in the same way.
- A zero byte becomes `_` on every system. A zip and a pax header can hold one.
- macOS: APFS stores only valid UTF-8, so invalid bytes become `_`, as on Windows.
- A name the file system refuses for another reason, such as its length, fails the run with `Error::Io`.

## Permissions and times

- Permissions are given when a file or folder is made, not afterwards by path. Setuid, setgid and sticky are left out. The owner can always read and write, since the run itself has to.
- A folder's entry can come after its content. It then only takes permissions away.
- Folder times are set last, because writing into a folder changes them. The standard library cannot set the time of a symbolic link.
- A time the file system refuses is left as it is. On Windows, 0 and the largest value of a `FILETIME` are refused by the standard library.

## Limits

- Bytes are counted as they are written, not as the archive declares them. Holes in sparse files count.
- `max_files` counts every entry, skipped ones too, and every folder made because an entry needed it. The entry for the top folder does not count, except when a zip repeats it (`reading-zip.md`).

## Progress

- The app's callback runs each time input is read, after each entry of a zip's directory, after the password is checked against an encrypted entry, after each piece of content, and after each entry. Empty files compress to almost nothing: without the last, 5,000 of them came out of one read, with one call. What is read to check a password calls it too, but does not add to the number (`reading-zip.md`).

## Cleaning up

- The unfinished file is always removed. Without `keep_completed_files` the whole destination is.
- `remove_dir_all` of the standard library holds one folder open per level on Unix. With at most 200 open files it failed on 1,900 nested folders (measured 2026-12-30, Linux, Rust 1.96), so a removal that does not recurse takes over when it fails.
- On Windows a file that another program has open cannot be removed. The error is 32 (sharing violation), whose `ErrorKind` is not `PermissionDenied`. Each removal is tried again for half a second. What still cannot be removed is named in `Error::LeftBehind`.
