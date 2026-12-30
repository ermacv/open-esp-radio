# HIL scenario: a station with the least memory

The cases of [`station`](../station/README.md), whose library they are, against
[`hil-station-small`](../../images/station-small/README.md). What they judge is the same; the rates are told.

```console
cargo hil run station-small --board <id> --features ''
cargo hil run station-small --board <id> --features dut=speed
```
