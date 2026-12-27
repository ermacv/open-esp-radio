# The profile service

What a hart does with its time, asked while the image runs a case's command.
Each question is a module with requests of its own, so an image serves those
it has the part for, and its keys say which.

| Question | Module | By |
|---|---|---|
| which function takes the time | `sampler` | the ticks of the chip's sampler: shares, by chance |

Every request is an observation, answered in the console's step that read it, and
the ticks are a stream: a command of the image's own service runs meanwhile.

## The sampler

`Start` begins a session and opens the stream of its ticks, up to 30 an event; `Stop`
ends it at its next tick. The last event has the account. A start beside a session that
runs says so, and opens the stream of that one. **The sampler says when to look**
(`Sampler::poll_ticks`): 30 ticks wait or the session ended, so a tick wakes nobody by
itself. Each tick goes from the sampler's queue into the link's frame; the service holds
no table and no buffer, and the host names the ticks' functions
([`analysis/profile`](../../../analysis/profile/README.md)).

An image mounts it beside its own service:

1. a `sampler::Storage` in its critical data, whose handler its interrupt table
   binds above every level it wants to see, on TIMG1 T0. It is made with that entry and the
   wake entry of hart 0's executor, on which the console runs. Its `Harts` say whether a tick
   looks at hart 1 too (`Hart1::counter`), of which it tells the program counter alone;
2. `oer_hil_agent::profile::served` over what `Storage::init` gives, as an
   observing value;
3. `profile::sampler::Request` in its `image_keys!`, composed by `Either`;
4. `instrumentation = ["profile"]`, if the table is to name callers.

The probe [`esp32s31-profile-shares`](../../probes/esp32s31-profile-shares/README.md)
is the example. Any scenario over such an image takes `--profile`
([the harness](../../host/harness/README.md)).
