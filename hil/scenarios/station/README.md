# HIL scenario: a station in the router's network

One board runs [`hil-station`](../../images/station/README.md). The stand's router serves a network of 802.11n,
20 MHz wide but where the case says 40, whose name and passphrase are drawn for each case and are neither printed nor kept. The laptop
listens on the channel where a handshake is to be seen, and this host sends its stream and its datagrams by the
router.

| Case | What is checked |
| --- | --- |
| `echoed` | What the station echoes of 20 and of 40 Mbit/s, and a lone datagram's time. Told: the scenario [`station-and-access-point`](../station-and-access-point/README.md) has the same of an image with both roles |
| `wpa2` | A wrong password ends as one: a failed handshake, or the access point's farewell with reason 2 or 15. The right one links, by a pre-shared key, with management frames protected. The ear heard an open handshake |
| `wpa3` | The same by SAE, whose wrong password ends the SAE exchange |
| `a-password-with-an-identifier` | The network's password has an identifier in SAE. A station that names another is refused with status 123, and its host is told so; one that names it joins by SAE, and 9 of 10 pings come back |
| `overriding` | The network's RSN element has the pre-shared key alone, and SAE lies in the elements of RSN overriding. A station of WPA3 joins by SAE and one of WPA2 by the key, each naming the element in its request, which the ear heard |
| `transition-over` | A station whose profile takes WPA2 and WPA3 joins a network of both by SAE. Its request, which the ear heard at least once, says that it can protect management frames and does not require it, and the link has them protected. Where the network says that its transition is over, the station does not join the same name with WPA2 alone; where it says nothing, it does |
| `traffic` | An address; 9 of 10 pings of the router and 9 of 10 datagrams of this host come back; 64 KiB go over TCP and come back whole. No frame that the MAC acknowledged was lost for want of room |
| `a-silent-peer` | Two connections of this host's TCP. One says nothing for 40 s, answers what the device asks it meanwhile and has its echo behind. Then the router drops all between the two for 35 s, which ends by its own time: the device ends that connection, a new one has the server's one seat at once, and the old one is told by a reset. The router has none of the rules left |
| `again` | A disconnect and a connect give the same link, and the same behind the radio's end and its second start, with the same address |
| `names` | In an image with the feature `names`: a program of the station's looks names up by the server of its lease, the stand's router. Its own name is found twenty times, a name that it does not know is none, one that it refuses is a failure, and `.local` and a written address are asked of nobody. Then the router answers no question any more, and the program hears so after 14 seconds |
| `found-by-its-name` | In an image with the feature `names`, which is found as `oer-echo.local` with an echo: this host is the access point by the laptop's radio and asks for the name as of a server twenty times, and its own resolver, Avahi, finds the name and lists the echo. The station finds a service that Avahi tells here, by its host, in its list and by its name, and a host that nobody has is silent. Then the station takes its leave: it answers no more, and Avahi has forgotten it |
| `groups` | In an image with the feature `groups`, whose echo over UDP hears three groups of hosts: this host is the access point by the laptop's radio and sends 50 datagrams to each, of which 45 are echoed, and none of 50 to another group; of a hundred that the station sends to one, 90 come here. A group's frame is not acknowledged |
| `answers-as-it-comes-back` | The station goes while it echoes 20 Mbit/s, four times by its leave and four by its radio's end, and joins again in the same boot. Its first echo comes within half a second of each link: answers wait for a neighbor as the link comes up, and the question for it may reach the access point before that lets the station speak |
| `five-minutes` | The router renews its group key every 30 s, which a station has to answer to keep its link. Ten datagrams a second go to the device and come back: the link never falls, no more than 30 of 3 000 are missing, and at the end the radio is down within 5 s, which it is once every buffer is home |
| `restart-pmf-required` | The device is reset while its link stands, in a network of WPA2 that asks for protected management frames. The access point puts its new joining off while it asks the old one, which the ear heard, and then takes it: one Connect is enough |
| `protected-beacons` | The laptop serves a network of WPA3 that protects its beacons and renews their key every 30 s, and pings the device 100 times, once a second: 95 come back, the link never falls, and at the end the beacons verify by the network's key. The network has its name in Message 3, and the router hears that the station's request asks for it. Read out: how often that changed, for the laptop signs with a key that it gave nobody until its first renewal |
| `a-told-network-by-wpa2` | The router has two networks of HE in a set of BSSIDs, and the first one's beacon tells of the second. The laptop joins the second, which is the router's trial. Then the station does, by the security that the first one has not: it leases, and ten pings come back; the router forgets its hardware address, has to ask everybody for it by the group key, and ten come back again. Read out: the network's index, what its profile has, and whether the beacon says that it tells of all |
| `a-told-network-by-wpa3` | The same the other way round, the first network by WPA2 |
| `a-told-network-five-minutes` | `five-minutes` in the told network, and the router's question to everybody is answered behind it |
| `the-network-that-tells` | The station in the first network, whose own beacon it is, by the map of a set: a minute of the same |
| `a-told-network-ends` | The router ends the told network, and the other goes on: the link is over within a minute, and the station finds the network no more |
| `echoes-legacy` | An access point without HT, by WPA2: 100 lone datagrams of 56 octets, one each 20 ms, all come back, 95 of them within 20 ms, behind ten that let the router make its agreement, and the last frame went by a rate without an MCS each way |
| `echoes` | The same datagrams in a network of 40 MHz |
| `absent` | A network that is not on the air is not found, three times, and the device says so; then it is on the air, and is joined |
| `gone-for-good` | The access point says farewell and is gone: the station looks for it as often as its policy says and gives up; then it is there again, and is joined |
| `lost-and-found` | The access point's frames end without a word: the station says that it lost it, and joins it by itself once it is there again, three times, within ten seconds of that, with datagrams each time |
| `restarts` | The radio ends with its link up and starts again, three times in one boot, at 40 MHz by WPA2: the same link, and datagrams each time |
| `cold-starts` | Ten boots from no power, each with three joinings at 40 MHz by WPA3, and datagrams in each |
| `fifty-runs` | Fifty runs of the radio in one boot, at 40 MHz by WPA3: a start, a joining, a lease, two seconds of datagrams each way, an end. The same link each time, and the radio never stops by itself; the median of the last ten is within 10 % of the first ten's each way, and within 20 % in the time to the link |

| `overlap-search` | A network of the laptop at 40 MHz that asks for reports each 10 s, and the router a neighbour without HT on its second channel, 9: the station leaves its channel to look at the others, two absences begin 400 ms apart at the least; it reports channel 9 within two searches; the network narrows, the link goes on, and a second behind the report no frame of the station goes at 40 MHz. The observer heard it |
| `overlap-unasked` | The same, but that the network takes no report: the station stays on its channel, and the network at 40 MHz |
| `absences-lose-nothing` | In a network of the laptop at 40 MHz the station looks for overlapping networks, one absence some 400 ms behind the other, while echoes go to it each 3 ms for 40 s and then each 10 ms. No frame that it acknowledged as it left is refused. The echoes that did not come back are told |
| `width-follows` | A station joins that network once it has narrowed, and the neighbour goes: the network widens some 50 s later, and within a second the station sends at 40 MHz, by the same association. How many frames the access point sent at 40 MHz before the station answered one is told |
| `foreign-width-follows` | The same with the stand's second router as the access point, and the laptop the neighbour and then the listener. What the access point sends at is told and not judged |
| `foreign-width-two` | That network widens under two stations, the device and the laptop, and both join it again once it is wide; the router listens. The device's link stands. What the access point sent each of them at, narrow, widened and joined wide, is told beside what it says of them itself: a fault of one station is told from one of the access point's |
| `foreign-chains` | Datagrams and a stream each way for ten seconds with the second router as the access point, at 20 and at 40 MHz. The streams are whole and the link stands. Told beside each figure: how loud the access point hears the device, how busy it finds the channel, the rates and the repeats that the router hears each way, and the lengths of the device's chains |
| `an-agreement-a-tid` | The second router has datagrams of the highest class for the device, and then 60 Mbit/s of others. The device answers by BlockAcks of both TIDs, 7 and 0, whichever the access point asked for first, and 50 Mbit/s come at the least. With one agreement for all TIDs one of the two came by single frames, and the many at 21.7 |
| `a-long-way` | A stream each way at 40 MHz, over a way to the second router's stations that is 20 and 60 ms longer. The same is told, how soon the first megabyte of the device's was here, and how long echoes take while the stream goes, there as in `foreign-chains` |
| `network-stands` | This host sends more than the link carries, and the device's program computes for a second at a stretch, ten times, so its network takes nothing meanwhile: the link never falls. Between two it takes what comes for a second. Read out: what came, and what the radio refused |
| `ht20-light` | This host sends 10 Mbit/s for as long, which every image carries, the one with the least memory too. No frame that the MAC acknowledged is lost for want of room |
| `ht20-both-ways` | The device sends as fast as it can for ten seconds, and this host sends it 10 Mbit/s for nine of them. No more than one of a hundred of these is missing at the device, and none that the MAC acknowledged is lost for want of room: what a socket holds ready to send leaves blocks for what comes |
| `ht40-both-ways` | 40 Mbit/s of datagrams each way at once: 35 and more each, 72 and more together |
| `ht40-both-ways-65` | 65 Mbit/s each way, which the air carries nearly: 95 of a hundred lone echoes over TCP are back within 50 ms |
| `ht40-both-ways-full` | More each way than the air carries: neither way is under 10 Mbit/s, none that the MAC acknowledged is lost for want of room, and 95 of a hundred lone echoes over TCP are back within 150 ms, for they wait in the router's queue too |
| `ht40-stream-both-ways` | A stream of 30 Mbit/s over TCP, which the device sends back as it comes: 25 and more each way |
| `ht40-stream-sends`, `ht40-stream-receives` | A stream of whole segments over TCP one way for ten seconds, as fast as it goes. Told alone; every octet comes |
| `ht40-short` | Datagrams of 64 octets to the device, as fast as this host and the router send them. Told alone |
| `ht20-sends`, `ht40-sends` | In a network of that width the device sends datagrams of 1 472 octets to this host for ten seconds. Most of its frames with data went at MCS 7, as wide as the network, with the short guard interval, as the observer heard them |
| `ht20-receives`, `ht40-receives` | This host sends a little more than the link carries for as long. Most of the router's frames with data went at MCS 7, as wide as the network, as the observer heard them; the guard interval is the router's choice |

Behind every run of datagrams both ways each of the device's that did not come is in a count of its radio's: given up,
by its reason, or not taken. One in none fails the case, whatever the speed.

The five with the second router run in a build of the image that is [`near`](../../images/station/README.md) it.

`ht40-receives` and the four of both ways at 40 MHz are judged where the network has a hart of its own
(`station-two-harts`), and told elsewhere: one hart is slower than the air, and what it does not take it does not acknowledge,
so the router lowers its rate, which is no word on the link. The groups of an image built with `speed` hold the stand's
observer too: by its ear the cases of one way tell each rate that frames went at, with what kind they were of. The last fourteen are of an image built with `speed`, and need both channels of 40 MHz. **Beside each figure stands how busy
the channel was**, by the router's survey, for three seconds before and while the datagrams went: a figure without it
says nothing. Read out with it: what was missing, the busy share of the network's hart and of the console's where they are two, what one hart did for a frame (its cycles and instructions by who ran it, and what its fetches and its data waited for behind the cache), the length of the chains (the device counts
its own, the router's radio those that it sent), and what the radio refused while the datagrams went. With `--profile=1000` the run names the
functions that took the hart's time. The device keeps 8 192 ticks until the console takes them, 8 s at that period.

**Where one hart's time goes** is a table that such a run prints behind each case of datagrams or of a stream one way or both,
where the network has no hart of its own. A frame's cycles without the wait for interrupts stand in it twice: by who had
the hart (the engine, the driver, the bridge, the network, the program, the executor), at the data's level, in its
handlers and below, told by the ticks; and by what they went for: the instructions, at one price for all, the wait for
code and for data as the cache counted them, and what is left, which is over 5 % where the table does not hold. An
owner's instructions are its place's, parted by the ticks, so they are marked `~`. In the results
the same stands as numbers: `hart_by_the_datagram` or `hart_by_the_segment` in the case's measurement, and `hart-by-the-owner`.

Read out and not judged: how long a secret takes, the time from the link to the first lease, the round trips, and what the radio
refused of what it received, by reason, with what it lost for want of room at the network. A frame that cannot be
lent (an A-MSDU over several buffers, an MSDU of fragments) is copied into one of the network's four places, and
is lost where fewer are free than it has MSDUs.

[`station-two-harts`](../station-two-harts/README.md) runs the same cases against the image whose network has hart 1,
and [`station-small`](../station-small/README.md) against the one with the least memory. [`station-he`](../station-he/README.md) has cases
of its own, in networks of HE.

The laptop's ear shows that a frame was sent, and never that none was: a case whose handshake it missed is not judged.

```console
cargo hil run station --board <id> --features ''
cargo hil run station --board <id> --features dut=speed --profile=1000
cargo hil run station --board <id> --features dut=speed --profile=1000 --case ht40-receives
cargo hil run station --board <id>    # both, one behind the other
```
