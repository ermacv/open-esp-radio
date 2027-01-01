# The lab's phone

`oer-lab-phone` works a person's Android phone over `adb`, in its Wi-Fi settings alone, for the LAB service, which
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

- **What is not ours stays on the phone.** Its screen, its Wi-Fi state and its list name other networks. Each script
  (`script`) filters its answer there, down to places on the screen, a link of ours, a number. `answer` takes that form
  alone, and an error of it says how long the answer was. The screen's text is a file on the phone until the script
  ends.
- **The work begins and ends with the list of networks in front.** The grant and a joining open the Wi-Fi settings anew, which
  takes every window and page of theirs away, and look that the list is there; a joining does it behind itself too, whatever
  came of it. A window that does not close is an error at once: nothing is tapped.
- **A row is tapped where it is met.** The title of the settings lies over the upper part of the list and takes a tap there, so
  the list is drawn until the row rests below it.
- **What is ours is written down first** (`owed`): the networks that the phone was given. The lease's end takes back those, and nothing else.
- Its serial number is in the stand file alone, hidden there; a script goes over `adb`'s standard input, so no
  passphrase is in an argument list.

## The stand file

```toml
[phone]
kind = "android"
adb-serial = "…"   # as `adb devices` prints it
```

The phone's debugging is on, and it allows this computer. It has no screen lock: its screen goes dark by itself, the
shell may not change that, and each look at it wakes it again.

By hand, once: in the Wi-Fi settings' assistant both ways of leaving a network for a better one are off, and no network that
the phone knows is in reach. Else it leaves ours, which has no Internet, sooner or later.

## Its lease

`phone` is a resource, held exclusively.

- **The grant** wakes the phone and brings the list of networks to the front, with nothing over it. One that is away,
  does not allow this computer, is locked or has a window that does not close refuses the lease with that. A lease of the whole stand asks nothing of it.
- **The end**: every network of ours is forgotten. A phone with nothing of ours is
  ready without being asked, there or not. One that went away with something of ours is unavailable, and closes the air to
  nobody; once it is back, `cargo stand devices release phone`.

## Operations

`PhoneOperation` (`oer-lab-records`): `State`, `Country`, `Hears`, `RestartWifi`, `Join`, `Ping`, `Forget`. `Hears` is a scan of the radio's own, from which the phone lets our network's channel and level out and nothing else: it tells the radio from the screen. `Join` does what a person does, since the shell
of a phone without root may not join a network: the network's row, a tap, the passphrase, the dialog's button.

A dialog that comes meanwhile and says that our network refused the phone (`script::STANDS`) is the error of the joining.

```console
cargo stand phone state
cargo stand phone country
cargo stand phone hears --channel 6
cargo stand phone check
```

`check` has the phone join the router's network, of WPA2 at HT20 or as `--security`, `--format`, `--coexist` say, stops and starts it
with `--restart`, or the laptop's with `--laptop`, sends twenty echoes each way and has it forget the network.

The names of the settings' package and of the dialog's button are those of one phone, a OnePlus with Android 13; another
may have others (`script::PACKAGES`, `script::look`).
