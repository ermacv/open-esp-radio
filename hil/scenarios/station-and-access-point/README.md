# HIL scenario: a station and an access point on one radio

One board runs [`hil-station-and-access-point`](../../images/station-and-access-point/README.md). It joins the stand's router on channel 13 by WPA3,
and the laptop, which is this host, joins the network that it serves. Names and passwords are drawn for each case and are neither
printed nor kept.

| Case | What is checked |
| --- | --- |
| `both-up` | The station joins and then the network serves, and the other way about. Both stand on the router's channel, 9 of 10 datagrams to the station and 9 of 10 pings of the laptop come back, and the client stays as the station joins |
| `the-group-s-next-key` | Of an image whose network's group has its keys for ten seconds (`short-group-keys`): the station stands on the router's network, and the laptop on ours hears what goes to everybody for 30 s, two of a hundred may be lost. 49 of 50 datagrams of the station come back meanwhile. The laptop leaves behind the fifth change, having joined once, and was given the IGTK of the second Key ID |
| `one-alone` | In one boot each role runs alone, ends and gives way to the other, twice. Then each ends beside the other, which stays |
| `each-carries` | What each echoes of 20 Mbit/s, and both at once of 10 each: together no less than nine tenths of the slower one. So with a client that is awake and with one that sleeps, to which no more than one of forty datagrams, one each half second, is lost. Beside that is told what each echoes of 40 Mbit/s with the other at rest, as the case `echoed` of the scenarios of one role tells of their images |
| `one-stops-under-load` | Each echoes 10 Mbit/s, which is two flows of 10 of each role. Our network is stopped under it and started again, and then the station, while the other echoes on for 30 s: it loses no more than a tenth. Behind each, both roles carry the four flows again, nine tenths of each at the least. Told is how long a stop takes and how long until the role is back, and the longest silence of the other |
| `the-router-leaves` | The router goes with the laptop on our network. The station is given up as not found, no more than 10 of 100 datagrams of ours are lost meanwhile, and the client stays. The router comes back and is joined |
| `a-search-beside` | The station seeks a network that is nowhere while the laptop has 4 Mbit/s there and back: what that costs the stream and a lone datagram is told, beside the same without a search |
| `the-router-moves` | The router goes to channel 9. The station finds it there, our network goes with it and says so, and the client has joined once |

`cargo hil run station-and-access-point --board <board>` runs it.
