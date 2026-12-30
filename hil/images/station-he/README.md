# HIL station image with HE

[`hil-station`](../station/README.md) with `highest-format = "he"` in its manifest: the station says HE Capabilities at
20 MHz, asks for HE before the other formats, and answers Triggers and soundings while it is linked with HE. Its start is
the library's, on one hart.

It is the one image that speaks HE. An HE station owes more than runs have shown of ours (HE MU PPDUs, HE ER SU, its
report of a sounding), so no other image says it before they have.

The scenario [`station-he`](../../scenarios/station-he/README.md) runs it.
