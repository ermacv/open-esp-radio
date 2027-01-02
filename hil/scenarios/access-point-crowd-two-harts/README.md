# HIL scenario: the crowd, with the access point's network on hart 1

The cases of [`access-point-crowd`](../access-point-crowd/README.md) on
[`hil-access-point-two-harts`](../../images/access-point-two-harts/README.md), whose network runs on hart 1, and the radio and the
console on hart 0. That image has HE, and so have the router's clients: the rate that they hold is HE-MCS 7.

`cargo hil run access-point-crowd-two-harts --board <board>` runs it.
