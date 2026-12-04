# Durable host files

`oer-tools-os-durable` owns the file primitives every repository tool shares.
Each one that touches a file takes the file system as a value its caller
passes (`FileSystem`, object-safe, stateless, answering the kernel's
`io::Error`; `kind` answers what a path names, through a symbolic link,
`None` only for `ENOENT` (a dangling link included), and keeps every other
error; only `symlink_metadata` answers a link itself): `Host`, std's and
the kernel's, in production, and `Memory` (feature `test-support`) in a
test. `Host` makes one call of std or the kernel per operation and decides
nothing; it is the thin line to the disk, and no test reaches it.
`Memory` is a tree of directories, files and symbolic links in the test's
memory that answers each operation with the kernel's error numbers; a test
fails a chosen operation (`fail`, `fail_after`: a refusal with an errno,
or a write cut short), reads the paths each operation was asked for
(`asked`) and crashes it (`crash`), which keeps a file's content as its
handle last synced it and a directory's names as it was last synced. Its
new files and directories take their mode less a umask of 0o022, and each
node has an owner, `OWNER` (0:0) until `set_owner` gives it away. It has
one caller, who may do anything: no mode or owner refuses an operation,
and a refusal is a `fail`. Its symbolic links (`symlink`,
`create_symlink`) are followed as the kernel follows them, `..` included,
and a resolution past 40 links is refused (`ELOOP`, `path_resolution(7)`);
a directory's names (`read_dir`) come sorted, where the host gives the
kernel's order. The module's doc lists the rest of its differences from
the host.

- `atomic_write` and `atomic_json` replace a file atomically (the missing
  directories created and each synced in the one that holds it, a
  temporary file in the same directory, synced, renamed, then the
  directory synced). The rename is the acceptance point: a failure before
  it is `ReplaceError::NotReplaced` (the old file stays; the temporary is
  removed, and the error names one it could not remove), the directory's
  sync failing after it is `ReplaceError::NotKnownDurable` (the new file
  is in place, not known to survive a crash);
- `create_directories`: a directory chain created, and with
  `Durability::Synced` synced link by link;
- `jsonl`: JSON Lines logs whose records are committed by their newline.
  `append` cuts a torn tail back to the last newline first, keeps the cut
  bytes beside the log as `<log>.torn-at-<offset>-<unix ms>` and answers
  the cut (`Repair`); it takes a `Durability`, `Synced` (the record synced,
  a new log's name and the directories made for it too; a failed sync
  fails the call, is not retried, and the record may or may not be on the
  disk) or `Cached`, and the time a cut tail is kept under. `read_strict` answers the committed records and the
  tail (`Committed`), refusing a committed line that does not parse;
  `read_lossy` skips such lines; neither reads the tail as a record.
  `retain_newest` keeps the newest records and `rewrite` replaces the
  records its edit answers, keeping every other committed line byte for
  byte; both write through `atomic_write` and cut a torn tail as `append`
  does. The caller excludes a second writer;
- `sha256_file` and `sha256_bytes`, lowercase hex;
- `unix_millis` and `unix_seconds`, wall-clock time;
- `xdg`: the user's state directories. Every cache, store, lock directory and
  configuration a tool keeps outside a checkout lies below
  `open-esp-radio/` of `$XDG_CACHE_HOME`, `$XDG_DATA_HOME`,
  `$XDG_CONFIG_HOME` or `$XDG_STATE_HOME` (state a program must not lose,
  such as the LAB service's), an empty variable counting as unset, through
  `xdg::path` or, where a tool has its own override variable,
  `xdg::overridable`.

It depends only on `serde`, `serde_json`, `sha2` and `rustix`, whose error
numbers `Memory` answers with.

```console
cargo test -p oer-tools-os-durable
```
