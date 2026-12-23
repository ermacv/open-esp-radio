# IEEE 802 wire

`oer-protocols-ieee802-wire`: what every IEEE 802 wire carries alike. An `Eui48` is an
address field's octets, whatever they are; `IndividualAddress` and
`GroupAddress` are the kinds its I/G bit tells apart, kept by whoever admits a
frame. An `EtherType` is the number that names a frame's payload, and
`ethernet::EthernetHeader` the header of an Ethernet II frame, in which a network
hands its frames to any of these wires. The IEEE 802.11 and the network codecs stand on it; its one dependency
is `oer-portable-values-wire` (`oer-tools-test-layers`).
