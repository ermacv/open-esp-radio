# HIL scenario: a station whose network has a hart of its own

The cases of [`station`](../station/README.md), whose library they are, against
[`hil-station-two-harts`](../../images/station-two-harts/README.md): the radio and the console run on hart 0, the
network and its users on hart 1. The cases of speed tell how busy each hart was.

```console
cargo hil run station-two-harts --board <id> --features ''
cargo hil run station-two-harts --board <id> --features dut=speed
```
