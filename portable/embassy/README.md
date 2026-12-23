# Embassy bindings

These crates bind Embassy facilities to driver contracts. Chip radio
execution belongs to the [radio runtime domain](../../soc/espressif/family/platform/executor/README.md), which
holds no Bluetooth runtime.

| Location | Responsibility |
| --- | --- |
| `time/` | `EmbassyClock`, the `oer_portable_time_values` clock over Embassy time |

An adapter can retain state required by its external contract.

[`exec/executor`](../../soc/espressif/family/platform/executor/) is the Embassy platform binding:
executor wake-up and timer-queue ABI (`src/{executor,time_driver}.rs`);
applications supply interrupt and timer capabilities. It has no radio policy
or PHY initialization. Image time is [`time`](../time/embassy/)'s `EmbassyClock`, which
chip PHY and the runtimes take as an `oer_portable_time_contracts_clock::Timer`; chip PHY remains
executor-independent.

Final memory profiles, static claims, IRQ binding and whole-radio lifecycles
belong to the integrating image (`examples/`, `hil/images/`). Monitor handoffs
are runtime code in [`ieee80211/runtime`](../../protocols/ieee80211/runtime/).
None of them is an executor binding. An executor-free service never depends on an adapter. The
[architecture](../../docs/architecture.md) defines the ownership direction.
