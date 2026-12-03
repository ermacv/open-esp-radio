# HIL wire contract

Host and firmware must use the same framing version, defined by
[`FRAMING_VERSION`](src/framing.rs), and must agree on the key of every
message they exchange. A frame of another framing version is rejected before
its header is interpreted. A device frame is the response to the host's
request whose ID it carries only when its key is the endpoint's response's
or `base::Rejected`'s; a frame of any other key answers no request.

## Framing

Source types are authoritative. A frame is:

```text
00 00 | COBS(fixed-header | postcard(body) | CRC32C) | 00
```

The 40-byte little-endian header contains magic `ORHL`, framing version,
request/device kind, boot ID, message sequence, session ID, request ID, the
message's key and the payload length. CRC covers header and body. A wrong kind
or framing version is rejected before the body is decoded; the key selects the
body's type. A frame that does not decode (text, a torn or corrupted frame)
is counted and skipped on both sides; on the host, another framing version
ends the link.

A body is at most `MAX_POSTCARD_BYTES` octets and a frame at most
`MAX_WIRE_FRAME_BYTES`, the same constants of this crate on both sides: the
encoder refuses a longer body, and the decoder counts a longer frame as an
overflow and skips it.

## The channel

The host decides what a device may send. The device sends a frame only as
the reply to a host request, carrying that request's ID, and as its boot's
`base::Hello`, its first frame, with request ID 0; nothing else. The
channel is an ordered byte stream to one peer: a lost frame is detected (a
device frame by the gap in its boot's message sequence, which the host
counts as missing; a host frame by its missing reply, which leaves the
request unconfirmed) and not repaired, a repeat or a reordering of a boot's
message sequence ends the link, foreign bytes between frames (the ROM's
text, the device's `OER-DIAG` lines) are allowed, and datagrams are outside
it.

## Image keys

A boot's first frame is its `base::Hello`: how many keys the image serves, a
digest of them and the image's identity (`image_crc32`,
on a staged image the stage-two payload CRC-32 the bootstrap checked and the
image bundle records). The host refuses a board that runs another image than
the one it built. The host pages the sorted keys with
`base::GetImageKeys` and checks them against the digest. The set is the union
of the keys of the services the image mounts, base module included: each
endpoint and its response.
The image computes it at compile time
([`oer_protocols_hil_agent::image_keys!`](../agent/README.md#image-keys)); a request
with any other key is refused as unsupported. The host accepts an image for a
scenario when the set holds every key of the services the scenario requires;
other keys are accepted.

## Discovery and boot identity

Read-only attachment discovers a running runtime with `base::GetHello` in an
envelope whose boot ID and session ID are zero. The reply is a correlated
`Hello` carrying the current nonzero boot ID; all subsequent requests bind to
that boot. This exception admits no other request. Firmware that rejects
discovery must be explicitly updated; the host never resets it to obtain
status. The host counts a boot's message sequence from the first frame it
sees of that boot, whatever its number; a frame of another boot ends every
request of the earlier one.

`base::GetLinkHealth` does not initialize the runtime or consume retained
results. A status observation preserves cumulative link
counters
instead of applying a new workload's acceptance criteria to previous activity.
