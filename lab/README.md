# The stand's tools

`lab/` holds the shared stand's equipment and its programs (the
[repository layout](../docs/repository-layout.md)). It stands on
[`board/`](../board/README.md) for one board. The stand has one user; a tool has no
protection against its operator. A tool runs as the operator, takes what
the host's one-time setup gives that account (a group, a udev rule, a file
capability), and checks nothing of its operator: no sudoers policy, no
root-owned copy of a program, no check of an installed file's owner or
mode. What coordinates runs stays: the LAB service's leases and their
claims.
