# The stage-two image

`oer-soc-espressif-family-stage-two`: the format of the image that the bootstrap copies to PSRAM and enters. It has no
hardware access and no `unsafe`.

`Header` is little-endian words at the image's start: its magic, the ABI version (2), its load address, entry, bounds and
size, the used harts (`harts_of`: a bit a hart with a task stack, which the bootstrap reads as a constant) and the CRC-32 of
the payload at `CRC_OFFSET`, which `oer-portable-values-checksum`'s `RecordCrc32` computes with that field read as zero.

The runtime's link writes the header from the family's facts, the packer (`build/image/build`) stores the checksum, and the
bootstrap reads both. The packer holds the format by the same facts and `fixtures/stage-two.txt`, against which this package
and the packer are both tested.
