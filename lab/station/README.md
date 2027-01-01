# A client of an access point

`oer-lab-station` makes a radio of the laboratory's the client of an access point: `wpa_supplicant` on an interface of its
own, an address and the way to the access point. It knows no equipment. Its two readers are the router's driver
([`oer-lab-router`](../router/README.md)), over SSH, and the laptop's ([`oer-lab-laptop`](../laptop/README.md)), over a
shell of this host.

| Part | What it is |
| --- | --- |
| `client::Client` | the network to join, checked: its name, its passphrase, one channel, WPA2 or WPA3, an address by DHCP or a given one, whether it sleeps between its frames, and whether its program tells of the group's keys |
| `client::Place` | where it is on its machine: the radio, the interface, the directory of its files, the DHCP client, the routes |
| `client::join` | one membership, from its joining until its `Member` is cancelled |
| `client::crowd` | many clients of one radio, 1 to 15: an interface, an address on the air, a lease and a table of routes for each, and one program for all. Each answers ARP for its own address alone; one of them leaves while the others stay |
| `client::tries` | an attempt of some seconds: how often it joined, and what refused it |
| `ping` | a series of echoes, and its report |
| `serve::Served` | the other side: a network of ours, checked, and the file of `hostapd` that serves it, for the laptop's radio and for the second router's |

- **It joins one way.** On a network of WPA2 and WPA3 it does what it was asked for, and nothing else.
- **It has joined** when its keys are in, it has its address, and a packet from that address to the access point takes the
  radio. A machine with another link into the same network answers and sends over that one, so such a membership is
  refused.
- **It leaves** by the end of its program, which tells the access point. Its interface, its files with the passphrase, its
  routes and its rule go after it. `Place::leave_script` does the same for a client that was cut.
- **Its report** counts the packets of the interface from the joining on, so a load that went another way is seen.
- **A failure** names the refusals that the program told of, with their reasons, and neither the network nor anybody's hardware.
- **Its keys** are told where the profile asks for it (`StationTells::Keys`), by their Key IDs: the program runs at its debug level then, at which
  it writes `[REMOVED]` for a key. The report has the last IGTK's.
- DHCP is asked once: a lease is not renewed.
