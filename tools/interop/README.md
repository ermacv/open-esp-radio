# `cargo interop`: our roles against `hostapd` and `wpa_supplicant`

Our station against `hostapd`, and our access point against `wpa_supplicant`, over the simulated radios of this computer's
kernel (`mac80211_hwsim`). Each message of an exchange is lost, doubled and late in turn. The tests have the same for two roles of
ours (`protocols/ieee80211/testing/radios`), with our own reading of the standard on both sides; here the other side is a
program that other hands wrote, and the ciphers of the kernel. **A difference is a find about one of the two**, and the standard
says whose.

It is a tool and no test: nothing starts it but a person, and CI builds it alone. It is run when the code of joining or of the
keys changes, and no merge waits for it. **The standard decides who is right**: no code of the product changes for a run to
pass.

```text
cargo interop --jobs 12                        every exchange of both roles, some five minutes
cargo interop group-key --role access-point    one of them
cargo interop --undisturbed                    without the troubles, below a minute
```

It ends with 0 where every run was right, with 1 where one was not, and with 2 where it could not run. A run that was wrong is run
once more, and both are told, with the directory of each below `target/interop/`: what each side said, each with its time, and
every message that went (`outcome.json`, `log`).

## The exchanges

| | |
| --- | --- |
| `wpa2` | Joining by WPA2, and leaving |
| `group-key` | The group's key changes each two seconds |
| `sae-hash-to-element`, `sae-hunting-and-pecking` | Joining by SAE in both of its ways, management frames protected |
| `protected` | Someone without a key says that each of the two leaves, and that the client associates anew: each asks the other by SA Query, and the link stays. Then the access point ends it, under the key |
| `pairwise-key` | `hostapd` changes the pairwise key each two seconds. Our access point changes it for nobody, and keeps the link of a client that asks |
| `second-leaves` | A second client comes and leaves, and the group's key changes behind it |
| `second-is-silent` | A second client is heard no more while the group's key changes |

Each message is disturbed in the one exchange that it belongs to. Two things are as the standard has them, and no fault:

- **What goes while a pairwise key changes may be lost**: both keys have one number, and the two sides take the new one at two
  moments (IEEE Std 802.11-2024, 12.6.19).
- **Where the last message of that change is lost, the link ends**, for the third comes again under a key that the station has no
  more; how it might read that is outside of the standard (12.6.7, NOTE 3). Our station has to come back by itself.

## What it needs

- The simulator's module, loaded once behind each start of the computer, which alone takes root:
  `sudo modprobe mac80211_hwsim radios=0`. It makes no interface in the system.
- `hostapd` of the laboratory (`cargo stand fixture build-hostapd`) and the system's `wpa_supplicant`. Both versions are printed.
- `unshare`, `ip` and `mount`, and a user's right to a space of its own.

## How it goes

- **Each run has a space of its own**, of networks, processes and mounts, without root: one radio of the kernel's, one program, and
  the tool. All of it goes with the tool, also as that is killed.
- **Our radio is the whole one of the tests**: the controller, the lanes and the data engine over the model of a port. The tool is the
  other end of its air (`ether`), and the air of the kernel's radio.
- **The ciphers are real.** The model of a port marks a frame as sealed and seals nothing; the tool does it with the keys that the
  port holds, and opens what comes as it comes there. The other side of each seal is the kernel's.
- **The time is the computer's**, for the kernel knows no other. So a run takes as long as it takes, and a frame is named by what it
  is, "the access point's second Message 3", and not by its number.
- **Numbered datagrams** go each way, to one and to everybody, twenty a second each. One that is missing says that a key was not
  where it should be, and one that comes twice says that a repeat was taken for a new frame. They are judged from the moment on
  at which both sides said that the link stands. What went before is told beside the run and is nobody's fault: the kernel gives
  all that it kept as its own port opens, before the other side's does. A missing one is told with the sequence number by which
  it left the kernel, which overtakes itself at times. Once in some hundred runs two of its processors
  take the numbers of two datagrams crosswise: both have one sequence number, and the second is a repeat to whoever receives it;
  or the packet numbers of CCMP run against the sequence numbers, and the one behind is a replay. Both are told and are no
  fault of ours.

## What it keeps its hands off

- **The switch of the computer's radios** (`rfkill`): a new radio is born as it stands, and the laptop's Wi-Fi, which is the
  laboratory's, may be off. The tool switches its own radio on, by its number, and refuses where that is not known for sure.
- **The regulatory domain**, which is one for all radios that do not keep their own, in every space: the kernel would take our
  beacons' Country element for a hint of where the computer is. The tool takes that element out.
- **Other spaces' links**: the kernel ends the connections of whoever has the netlink port of a program that ended, whatever the
  space. So the processes of each space are counted from a number of its own.

## What it does not show

- Nothing of the radio, of the MAC or of the speed: the port is a model, and every frame takes 0.3 ms of the air to our side.
- **A client that sleeps**: the kernel's simulated radio takes the order to save power and never says that it sleeps.
- The IGTK's frames, which go to the group: none of these exchanges has one.
- What phones, Apple's or Windows do otherwise.
