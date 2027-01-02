# The lab's phone

`oer-lab-phone` works a person's Android phone over `adb`, by the commands of its Wi-Fi, for the LAB service, which
alone builds it ([`oer-lab-service`](../service/README.md)). It is a client that is not ours: it sleeps, and it joins
as people's phones do.

**It is equipment of the stand**, lent by a person. What may be done with it without asking:

- its screen is read, and a picture of it taken where the work needs one;
- anything in its settings is pressed, and any window closed;
- the settings of its Wi-Fi, its access point, its screen and its power are changed, and it is started anew;
- saved networks that are in the way of a run are deleted.

Never: calls, messages, mail, accounts, purchases, personal files, the installing of programs, a reset to the factory's state.
Its name, its passwords, its serial number, its addresses and the pictures of its screen go into no file of the repository and
into no record of a run.

This package does less than that, and a person or a session by hand does the rest:

- **What is not ours stays on the phone.** Its Wi-Fi state, its scan and its list name other networks. Each script
  (`script`) filters its answer there, down to a link of ours, a number, a word. `answer` takes that form
  alone, and an error of it says how long the answer was.
- **Its screen is neither read nor touched.** A network of ours is offered to it (`cmd wifi add-suggestion`), and it joins by
  itself. It saves none that it was offered: with the offer taken back it has nothing of ours.
- **What is ours is written down first** (`owed`): the networks that the phone was given. The lease's end takes back those, and nothing else.
- Its serial number is in the stand file alone, hidden there; a script goes over `adb`'s standard input, so no
  passphrase is in an argument list.

## The stand file

```toml
[phone]
kind = "android"
adb-serial = "…"   # as `adb devices` prints it
```

By hand, once:

- the phone's debugging is on, and it allows this computer;
- at the first offer it asks on its screen whether it may join networks that the shell suggests: it may;
- in the Wi-Fi settings' assistant both ways of leaving a network for a better one are off, and no network that
  the phone knows is in reach. Else it leaves ours, which has no Internet, sooner or later.

## Its lease

`phone` is a resource, held exclusively.

- **The grant** asks for its Wi-Fi state, and switches its Wi-Fi on where it is off. One that is away or
  does not allow this computer refuses the lease with that. A lease of the whole stand asks nothing of it.
- **The end**: the offer of every network of ours is taken back, which the phone leaves with it. A phone with nothing of ours is
  ready without being asked, there or not. One that went away with something of ours is unavailable, and closes the air to
  nobody; once it is back, `cargo stand devices release phone`.

## Operations

`PhoneOperation` (`oer-lab-records`): `State`, `Country`, `Hears`, `RestartWifi`, `Join`, `Ping`, `Find`, `Forget`. `Hears` is a scan
of the radio's own, from which the phone lets our network's channel and level out and nothing else. `Join` has the way named by
which the network is joined, WPA2 or WPA3: the phone does not choose. The offer stands until `Forget`, and the phone comes back
to the network by itself. `Find` is one ping to a name of the local network: the address comes back that the phone's own system
found.

```console
cargo stand phone state
cargo stand phone country
cargo stand phone hears --channel 6
cargo stand phone check
```

`check` has the phone join the router's network, of WPA2 at HT20 or as `--security`, `--format`, `--coexist` say, stops and starts it
with `--restart`, or the laptop's with `--laptop`, sends twenty echoes each way and has it forget the network. Behind `--restart` nobody asks the phone to come back.
