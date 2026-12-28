//! The radio taken from the host, given back to it, and its captures.

use oer_lab_capture::{Machine, monitor::shell, quote};

use crate::Result;

/// The mark of a radio that the service holds, beside the helper's state.
pub const MARK: &str = "held-by-the-service";

/// The laptop's radio by the interface that the host has of it.
pub struct Radio<M> {
    pub(crate) machine: M,
    /// The interface that the host has, a word of the shell.
    pub(crate) interface: String,
    /// The mark's directory, quoted, and the one of the helper's state.
    mark: String,
    pub(crate) state: String,
}

impl<M: Machine> Radio<M> {
    /// The radio of `interface` (`wlan0`), the helper's state in `state`.
    ///
    /// # Errors
    /// `interface` is no name of one.
    pub fn new(machine: M, interface: &str, state: &std::path::Path) -> Result<Self> {
        let named = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.');
        if !(1..=15).contains(&interface.len()) || !interface.bytes().all(named) {
            return Err(
                "[local_station].interface is no name of an interface: 1 to 15 letters, digits, `-`, `_`, `.`"
                    .to_owned(),
            );
        }
        let text = |path: &std::path::Path| {
            path.to_str()
                .ok_or_else(|| "the runtime directory's name is no text".to_owned())
                .and_then(quote)
        };
        Ok(Self {
            machine,
            interface: quote(interface)?,
            mark: text(&state.join(MARK))?,
            state: text(state)?,
        })
    }

    /// Shell that sets `phy`: the interface's, or this host's one where the interface is gone.
    pub(crate) fn phy(&self) -> String {
        format!(
            "if test -e /sys/class/net/{0}/phy80211; then phy=$(basename \"$(readlink /sys/class/net/{0}/phy80211)\")\n\
             else set -- /sys/class/ieee80211/phy*; test $# -eq 1 && test -e \"$1\" || \
             {{ echo 'which radio is meant is not known' >&2; exit 3; }}; phy=${{1##*/}}; fi",
            self.interface
        )
    }

    /// Hold it for the service, where nobody works it by hand.
    ///
    /// # Errors
    /// Somebody does, or the host has no such radio.
    pub fn hold(&mut self) -> Result<()> {
        self.machine
            .run(&format!(
                "set -e\n{phy}\nif ! test -d {mark}; then\n\
                 for file in {state}/hostapd.pid {state}/wpa-supplicant.pid; do\n\
                 if test -s \"$file\" && kill -0 \"$(cat \"$file\")\" 2>/dev/null; then \
                 echo 'it is worked by hand: `lab/linux-net/open-radio-net managed` first' >&2; exit 4; fi\ndone\n\
                 if test -e /sys/class/net/mon0; then \
                 echo 'it is worked by hand (mon0): `lab/linux-net/open-radio-net managed` first' >&2; exit 4; fi\n\
                 mkdir -p -m 0700 {state}\nmkdir {mark}\nfi\n",
                phy = self.phy(),
                mark = self.mark,
                state = self.state,
            ))
            .map(drop)
    }

    /// Hold it, switch it on and take the host's interface away, so that it is free for one of ours. One that a cut
    /// run left without the interface is taken as well.
    ///
    /// # Errors
    /// [`Self::hold`]'s, or a step of it failed: [`Self::settle`] gives back what was taken.
    pub fn take(&mut self) -> Result<()> {
        self.hold()?;
        // SOURCE: tried on the laptop's AX211 (iwlwifi, kernel 7.3.9), 2026-12-24: a monitor beside the managed
        // interface hears that one's link alone, and setting its channel is refused (EBUSY). So the interface goes.
        self.machine
            .run(&format!(
                "set -e\n{phy}\n{switch}rfkill unblock \"$id\"\n\
                 for net in /sys/class/ieee80211/\"$phy\"/device/net/*; do\n\
                 test -e \"$net\" && iw dev \"${{net##*/}}\" del\ndone\ntrue\n",
                phy = self.phy(),
                switch = SWITCH,
            ))
            .map(drop)
    }

    /// The way to capture on the radio, once it is taken.
    pub fn listener(&self) -> shell::ShellHost<M> {
        shell::ShellHost::new(
            self.machine.another(),
            shell::Radio {
                phy: self.phy(),
                time: "date '+%s %N'\n",
            },
        )
    }

    /// The end state: the credentials of a network that was served gone, the host's interface alone on the radio, managed, down and without an address, the radio
    /// switched off, and no mark. A radio without our mark is not ours to touch, and is left as it stands.
    ///
    /// # Errors
    /// What is left. The mark stays, so that nobody takes the radio for free.
    pub fn settle(&mut self) -> Result<()> {
        self.machine
            .run(&format!(
                "set -e\ntest -d {mark} || exit 0\n{phy}\n{switch}\
                 for net in /sys/class/ieee80211/\"$phy\"/device/net/*; do\n\
                 test -e \"$net\" || continue\n\
                 test \"${{net##*/}}\" = {interface} || iw dev \"${{net##*/}}\" del\ndone\n\
                 if ! test -e /sys/class/net/{interface}; then \
                 iw phy \"$phy\" interface add {interface} type managed addr \"$(cat /sys/class/ieee80211/\"$phy\"/macaddress)\"; fi\n\
                 ip link set {interface} down\niw dev {interface} set type managed\n\
                 ip address flush dev {interface}\nrfkill block \"$id\"\n\
                 test \"$(cat /sys/class/rfkill/rfkill\"$id\"/soft)\" = 1\n\
                 iw dev {interface} info | grep -q 'type managed'\nrm -rf {state}/served\nrmdir {mark}\n",
                mark = self.mark,
                phy = self.phy(),
                switch = SWITCH,
                interface = self.interface,
                state = self.state,
            ))
            .map(drop)
    }
}

/// Shell that sets `id` to the radio's rfkill switch, and refuses one that is off by hand.
const SWITCH: &str = "id=\n\
    for entry in /sys/class/ieee80211/\"$phy\"/rfkill*; do test -e \"$entry\" && id=${entry##*/rfkill}; done\n\
    test -n \"$id\" || { echo 'the radio has no switch' >&2; exit 5; }\n\
    test \"$(cat /sys/class/rfkill/rfkill\"$id\"/hard)\" = 0 || \
    { echo 'the radio is switched off by its hardware switch' >&2; exit 5; }\n";

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::path::Path;
    use std::rc::Rc;

    #[derive(Clone, Default)]
    struct Played(Rc<RefCell<Vec<String>>>);

    impl Machine for Played {
        fn run(&mut self, script: &str) -> Result<String> {
            self.0.borrow_mut().push(script.to_owned());
            Ok(String::new())
        }
        fn start(&self, _: &str) -> Result<oer_os_process::owned::Child> {
            Err("nothing is started here".to_owned())
        }
        fn another(&self) -> Self {
            self.clone()
        }
    }

    const STATE: &str = "/run/user/1000/open-esp-radio/linux-net";

    fn played() -> (Played, Radio<Played>) {
        let played = Played::default();
        let radio = Radio::new(played.clone(), "wlan0", Path::new(STATE)).unwrap();
        (played, radio)
    }

    fn at(script: &str, what: &str) -> usize {
        script
            .find(what)
            .unwrap_or_else(|| panic!("{what} in\n{script}"))
    }

    /// The helper refuses by the same mark, and looks for it wherever it keeps state.
    #[test]
    fn the_helper_knows_the_mark() {
        let helper = include_str!("../../linux-net/open-radio-net");
        assert!(helper.contains(&format!("if test -d \"$RUN_DIR/{MARK}\"; then")));
    }

    #[test]
    fn a_name_that_a_shell_would_read_is_no_interface() {
        for name in [
            "",
            "wlan 0",
            "wlan0;x",
            "$(x)",
            "../wlan0",
            "an-interface-of-16",
        ] {
            assert!(
                Radio::new(Played::default(), name, Path::new(STATE)).is_err(),
                "{name}"
            );
        }
    }

    #[test]
    fn a_radio_is_marked_before_anything_of_it_changes() {
        let (played, mut radio) = played();
        radio.take().unwrap();
        let scripts = played.0.borrow();
        let [holds, takes] = &scripts[..] else {
            panic!("{scripts:?}");
        };
        assert!(at(holds, "worked by hand") < at(holds, &format!("mkdir {STATE}/{MARK}")));
        for changes in ["iw dev \"", "rfkill unblock", "ip link"] {
            assert!(!holds.contains(changes), "{changes}");
        }
        assert!(at(takes, "rfkill unblock") < at(takes, " del"));
    }

    /// The end state is written in one order whatever a cut run left, and the mark goes last: a step that fails
    /// leaves it, and `set -e` ends there.
    #[test]
    fn a_radio_is_given_back_whole_and_then_its_mark_goes() {
        let (played, mut radio) = played();
        radio.settle().unwrap();
        let scripts = played.0.borrow();
        let script = &scripts[0];
        assert!(script.starts_with(&format!("set -e\ntest -d {STATE}/{MARK} || exit 0\n")));
        let steps = [
            " del\n",
            "interface add wlan0 type managed",
            "ip link set wlan0 down",
            "set type managed",
            "rfkill block",
            "/soft)\" = 1",
            &format!("rm -rf {STATE}/served\n"),
            &format!("rmdir {STATE}/{MARK}\n"),
        ]
        .map(|step| at(script, step));
        assert!(steps.is_sorted(), "{steps:?}");
        assert!(script.ends_with(&format!("rmdir {STATE}/{MARK}\n")));
    }
}
