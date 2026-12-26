# HIL Ethernet service

A wire between the host and a network of the device: whole Ethernet frames, each in
parts that fit a message, and what the network counted.

| Request | Answer |
| --- | --- |
| `Give(Part)` | `Taken`; `Full`, when the device has no place for a frame: its first part again; `Gap`, when these are not the next octets; `TooLong` past 1 514 |
| `Frames` | `Opened`, and a stream behind it: each event is a `Part` of the device's frames, in their order, while the host gives credit |
| `Work` | What the network's diagnostics counted since this was asked last ([Diagnostics](../../../protocols/network/runtime/README.md#diagnostics)) |

A part has up to 512 octets, how many of its frame came before it, and whether more
follow. One that has none before it begins a frame, whatever came of another.

`Give` is an observation, answered in the console's step; `Work` is a command,
as the network's side answers it. `Carrier` is the handler of the frames over a `Wire`,
the image's end of whatever takes frames to its network. The parts are put together in the
place that the network reads, and its frames taken apart where it wrote them. A stream that is
opened anew tells a frame that was told in part from its first octet again.
