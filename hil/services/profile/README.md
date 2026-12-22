# The profile service

What a hart does with its time, asked while the image runs a case's command.
Each question is a module with requests of its own, so an image serves those
it has the part for, and its keys say which.

| Question | Module | By |
|---|---|---|
| which function takes the time | `sampler` | the ticks of the chip's sampler: shares, by chance |

Every request is an observation, answered in the console's step that read it:
a command of the image's own service runs meanwhile.

## The sampler

`start` begins a session, `take` gives the ticks that wait, up to 32, and says
how the session stands, `stop` ends it at its next tick. The account comes with
the answer that has the last ticks, once. The service holds no table: it moves
ticks, and the host names their functions
([`analysis/profile`](../../../analysis/profile/README.md)).

An image mounts it beside its own service:

1. a `sampler::Storage` in its critical data, whose handler its interrupt table
   binds above every level it wants to see, on TIMG1 T0 (hart 0) or T1 (hart 1);
2. `oer_hil_agent::profile::served` over what `Storage::init` gives, as an
   observing value;
3. `profile::sampler::Request` in its `image_keys!`, composed by `Either`;
4. `instrumentation = ["profile"]`, if the table is to name callers.

The probe [`esp32s31-profile-shares`](../../probes/esp32s31-profile-shares/README.md)
is the example. Any scenario over such an image takes `--profile`
([the harness](../../../tools/hil/harness/README.md)).
