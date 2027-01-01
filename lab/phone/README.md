# The lab's phone

`oer-lab-phone` works a person's Android phone over `adb`, in its Wi-Fi settings alone, for the LAB service, which
alone builds it ([`oer-lab-service`](../service/README.md)). It is a client that is not ours: it sleeps, and it joins
as people's phones do.

**It is a person's phone.** Touched are its Wi-Fi settings and their dialogs. Read are
its Wi-Fi state, those settings, the list of its saved networks for the number of ours, and what our own commands
print.

- **What is not ours stays on the phone.** Its screen, its Wi-Fi state and its list name other networks. Each script
  (`script`) filters its answer there, down to places on the screen, a link of ours, a number. `answer` takes that form
  alone, and an error of it says how long the answer was. The screen's text is a file on the phone until the script
  ends. There is no screenshot.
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

## Its lease

`phone` is a resource, held exclusively.

- **The grant** wakes the phone and brings its Wi-Fi settings to the front. One that is away,
  does not allow this computer or is locked refuses the lease with that. A lease of the whole stand asks nothing of it.
- **The end**: every network of ours is forgotten. A phone with nothing of ours is
  ready without being asked, there or not. One that went away with something of ours is unavailable, and closes the air to
  nobody; once it is back, `cargo stand devices release phone`.

## Operations

`PhoneOperation` (`oer-lab-records`): `State`, `Country`, `Hears`, `RestartWifi`, `Join`, `Ping`, `Forget`. `Hears` is a scan of the radio's own, from which the phone lets our network's channel and level out and nothing else: it tells the radio from the screen. `Join` does what a person does, since the shell
of a phone without root may not join a network: the network's row, a tap, the passphrase, the dialog's button.

A dialog may lie over the list. One alone is closed: the phone's word that a network refused it, where its text has a
name in it that the stand gives (`script::STANDS`). Of this join it is the error. Any other is named as the error and
left to a person.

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
