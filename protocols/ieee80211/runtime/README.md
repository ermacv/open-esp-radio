# Wi-Fi runtime

`oer-protocols-ieee80211-runtime`: the pumps that carry the sans-IO cores'
steps out on the lower-MAC port. A pump decides nothing and holds no
machine: it is a loop over its core's steps.

`installation::drive` carries one step of the [installation
machine](../core/installation/README.md) out, for every role and every
test. It answers each ask on the port, or on the data plane, at once,
passes each message and end on to its party (`Parties`), and returns the
step's rest. It is a loop of one `match` with no field, and the only caller
of the port's life transitions in the repository, by type: each takes a right
that only the machine holds, and the stop takes the stop's right, which the
step lends.

A begun start, retune or stop is polled in the same turn: the port's answer to
the poll is the machine's. A release's hardware stays with the binding that holds
the port. The data's places stay with the data for the installation's life: at
each stop's end they are lent the radio's `Stopped` and rest (`Parties::rest`).

Its test, `tests/drive.rs`, runs `drive` over the reference model: a release's memory step
waits for the network's units.
