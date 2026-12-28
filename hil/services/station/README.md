# HIL station service

What a host asks of a Wi-Fi station of the device.

| Request | Answer |
| --- | --- |
| `NameNetwork` | `Taken`, with the time that the secret of the password took; `Unfit`, of a length that none has; `NoSecret`; `Refused`, while the station is linked |
| `Connect` | `Linked`, with the channel, the AKM and whether management frames are protected; `GivenUp`, and why; `Refused`; `Replaced` |
| `Disconnect` | `Done`, once there is no link |
| `EndRadio` | `Done`, once all of the radio is down. The network is forgotten with it |
| `Read` | the station's own address, the link, how often one that stood was over, the IPv4 address, and when each came |
| `ReadRefused` | the units that the radio refused of what it received, by reason; `NoData` while no data flows |

`Read` is an observation, answered in the console's step. The others are commands, one at a time, and are
answered as the station is.

The password goes over the console of the stand, and the device keeps the secret alone.
