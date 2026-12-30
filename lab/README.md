# The laboratory

`lab/` holds the HIL stand's equipment and its programs: which boards there are,
who uses them and since when ([repository layout](../docs/repository-layout.md)).
Who has no laboratory needs nothing of it: `cargo fw` goes to the board itself then (`access/`). The stand has one user; a tool has no
protection against its operator. A tool runs as the operator, takes what
the host's one-time setup gives that account (a group, a udev rule, a file
capability), and checks nothing of its operator: no sudoers policy, no
root-owned copy of a program, no check of an installed file's owner or
mode. What coordinates runs stays: the LAB service's leases and their
claims.

After a lease a board is reset into its image and is ready again, with nothing proven of
what ran: a board's radio works only on its image's command. The router is granted again
only with its access point down, a resource whose emission is unknown closes the air, and a
client's release answers with what was left unavailable.

| Folder | Holds |
| --- | --- |
| `board/` | what the stand adds to an attached board: its hub port, power and ladder of resets |
| `router/` | the lab router and its SSH |
| `laptop/` | the Wi-Fi radio of the service's host |
| `capture/` | a capture of the air, on the observer's radio, the router's or the laptop's |
| `phone/` | a person's phone on USB, worked in its Wi-Fi settings |
| `access/` | the way to a board, for a program that works on one: directly, or through the service |
| `arbiter/`, `model/`, `records/` | the leases, the stand file's model, and the records the stand's programs exchange and store |
| `service/`, `client/`, `cli/`, `stand/` | the LAB service, its client, the client commands, and `cargo stand` over both |
| `station/` | a client of an access point, on the router's radio or the laptop's |
| `fixture/`, `linux-net/` | what the laptop's radio needs of its host: its launcher, its programs' builds, the one-time setup |
| `peers/` | ESP-IDF projects the stand's boards run beside ours |
