# HIL access point service

What a host asks of an access point of the device. What it asks of the radio whatever its role is, the
[link service](../link/README.md) has.

| Request | Answer |
| --- | --- |
| `NameNetwork` | `Taken`, with the time that the secret of the password took; `Unfit`, of a length that none has; `NoSecret`; `Refused`, while a network runs |
| `Serve` | `Serves`, with the channel; `GivenUp`, and why; `NoNetwork`; `Refused`; `Replaced` |
| `Halt` | `Done`, once every client was told and no network runs |
| `EndRadio` | `Done`, once all of the radio is down. The network is forgotten with it |
| `Read` | the access point's own address, the network, and how often one that ran was over by itself |
| `ReadClients` | the clients: the address, by what each joined, and since when; and how many came and went since the radio began |

`Read` and `ReadClients` are observations, answered in the console's step. The others are commands, one at a time.
