# HIL station service

What a host asks of a Wi-Fi station of the device. What it asks of the radio whatever its role is, the
[link service](../link/README.md) has.

| Request | Answer |
| --- | --- |
| `NameNetwork` | `Taken`, with the time that the secret of the password took; `Unfit`, of a length that none has; `NoSecret`. The image keeps it for the `Connect`s behind it |
| `Connect` | `Linked`, with the channel, the AKM and whether management frames are protected; `GivenUp`, and why; `NoNetwork`, as none was named; `Refused`, while the station is linked; `Replaced` |
| `Disconnect` | `Done`, once there is no link |
| `EndRadio` | `Done`, once all of the radio is down |
| `Read` | the station's own address, the link, how often one that stood was over, the IPv4 address, and when each came |

`Read` is an observation, answered in the console's step. The others are commands, one at a time, and are
answered as the station is.

The password goes over the console of the stand, and the device keeps the secret alone.
