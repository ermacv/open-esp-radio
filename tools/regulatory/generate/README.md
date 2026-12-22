# Regulatory domains' data

`protocols/radio/regulatory/facts/domains.toml` holds the rules of the
countries the radio knows: a subset of the `db.txt` of
[wireless-regdb](https://git.kernel.org/pub/scm/linux/kernel/git/wens/wireless-regdb.git)
(see the repository `NOTICE`), with the commit it is of. The regulatory
crate's recipe renders it into tables (`render_into`).

```console
cargo regdb <db.txt> <revision>
cargo regdb <db.txt> <revision> --write
```

The first compares the file with a `db.txt` at `<revision>` and fails when they
differ; the second takes the listed countries' rules from it. A country is
added by its `code` alone, then written.

Frequencies become kHz, powers mBm (milliwatts converted, rounded). `AUTO-BW`
and `wmmrule=` are not used by the domain and are dropped; `NO-OUTDOOR`,
`NO-IR` and `DFS` are kept. Any other flag, a listed country the database
lacks, an unparsable line, or a power or frequency the table's integers cannot
hold stops the run and names its line.
