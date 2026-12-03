# Durable host files

`oer-tools-os-durable` owns the file primitives every repository tool shares:

- `atomic_write` and `atomic_json` replace a file atomically (the missing
  directories created and each synced in the one that holds it, a
  temporary file in the same directory, synced, renamed, then the
  directory synced). The rename is the acceptance point: a failure before
  it is `ReplaceError::NotReplaced` (the old file stays; the temporary is
  removed, and the error names one it could not remove), the directory's
  sync failing after it is `ReplaceError::NotKnownDurable` (the new file
  is in place, not known to survive a crash);
- `create_directories`: a directory chain created and synced link by link;
- `jsonl`: JSON Lines logs whose records are committed by their newline.
  `append` cuts a torn tail back to the last newline first, keeps the cut
  bytes beside the log as `<log>.torn-at-<offset>-<unix ms>` and answers
  the cut (`Repair`); it takes a `Durability`, `Synced` (the record synced,
  a new log's name and the directories made for it too; a failed sync
  fails the call, is not retried, and the record may or may not be on the
  disk) or `Cached`. `read_strict` answers the committed records and the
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

It depends only on `serde`, `serde_json` and `sha2`.

```console
cargo test -p oer-tools-os-durable
```
