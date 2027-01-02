# oer-protocols-ieee80211-testing-radios

Whole radios of ours for a host test: the [controller](../../core/controller/README.md) with its roles, the real
lanes, and at their other end the data's level over the [model](../model) of a port. A testing package: no
product package depends on it (`oer-tools-test-layers`). The tests of the [runtime](../../runtime/README.md) run it, and one of the
[bridge](../../../bridges/ieee80211-ethernet/README.md) with a network of ours behind each engine.

| Module | What it is |
| --- | --- |
| `stand` | The plan of a run (`Plan`), what the application asks (`Do`), what a run showed (`Shown`), and a radio with a station |
| `own`, `both` | A radio with an access point, and one with both roles |
| `scripted` | The data's level that a test cuts, one thing at a time |
| `engine` | The level of an image: the data engine and the installation's machine over the model, a pass at a time |
| `network` | The network and the clients that a test speaks for |
| `tests/sleeps.rs` | Our station asleep between the beacons of our access point, each frame and several beacons in trouble |
| `ether` | One air for two radios, trouble with one of its frames, and the frames that went (`Went`) |
| `rules` | What the lanes and the level are held to in every run |

What stands behind the engine is the caller's: `Behind`, a network that the level asks and tells the time, that it
is to stop, and that its binding ends.
`Talks` takes nothing and sends a few bursts of data.
