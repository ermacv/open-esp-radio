# Register evidence

The source catalogs the register model cites (`[[sources]]`, each with its
`id` and its `SOURCE:` description); `cargo registers validate` checks that
every cited id is defined here.

Code, facts and pages cite a run or a reading by its record's `id`; the notes
of whoever made it are not in this checkout, and only a record may name them
(`a_note_outside_the_checkout_is_cited_by_a_record_alone`).

## A stand run's record

Its `kind` is `unattested-hil-observation`, and its `id` ends in the day of the
run. The description says, in this order as far as it is known:

1. the board by its label (`s31-a`) and its revision, and what else was on the
   air;
2. the image: its probe or program and the commit it was built from, the case,
   the lease or the run's number, the day;
3. what was seen, in numbers, and how often;
4. the raw file's SHA-256;
5. what was not run, or what the run does not show.

A board's serial number or address, another station's address and a network's
name or key are never in it.

## Probes no longer in the tree

| Probe | Last revision that builds it | Evidence that cites it |
|---|---|---|
| `hil/probes/esp32s31-facts` (`oer-hil-probes-esp32s31-facts`): the PAC-only hardware facts image | `ae4ced2f8` | `hw-sar.toml` (`HW17_S31_SAR_PREPARATION_20261027`) |

A citation of a probe's file reads it at that revision
(`git show ae4ced2f8:hil/probes/esp32s31-facts/…`).
