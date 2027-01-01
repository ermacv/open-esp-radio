//! The phone's operations, its grant and its end state.

use std::net::Ipv4Addr;
use std::time::Duration;

use oer_lab_records::phone::{PhoneCountry, PhoneEchoes, PhoneHears, PhoneJoined, PhoneWifi};
use oer_lab_records::router::EchoCount;

use crate::Result;
use crate::adb::Shell;
use crate::answer::{self, Over, Screen, Sought};
use crate::owed::{Ledger, Owed};
use crate::script::{self, Name, Passphrase};

/// How long a script may take that does one thing.
const SHORT: Duration = Duration::from_secs(10);
/// How long the screen's text may take: `uiautomator` waits until the screen rests.
const SCREEN: Duration = Duration::from_secs(20);
/// Between two looks.
const BETWEEN: Duration = Duration::from_secs(1);
/// How many looks a dialog, or the settings themselves, may take to come.
const LOOKS: u32 = 5;
/// How often the list is drawn up in search of a network: one that was started just now is not heard of at once.
const DRAWS: u32 = 20;
/// How often our network is tapped: a tap may miss a list that moves.
const TAPS: u32 = 3;
/// Between two taps.
const RESTS: Duration = Duration::from_secs(12);
/// From the first tap on a network until the phone has its address.
const JOINS: Duration = Duration::from_secs(60);
/// How often the phone is told to forget a network before that is a failure.
const FORGETS: u32 = 5;

pub struct Phone<S> {
    shell: S,
    ledger: Ledger,
}

impl<S: Shell> Phone<S> {
    pub const fn new(shell: S, ledger: Ledger) -> Self {
        Self { shell, ledger }
    }

    /// It is there, allows this computer, and is not locked.
    ///
    /// # Errors
    /// What its owner has to do.
    pub fn is_ready(&mut self) -> Result<()> {
        self.clears()
    }

    /// The list of networks is in front, and no window lies over it: what was left there is closed.
    ///
    /// # Errors
    /// One does not close, or the settings do not come.
    fn clears(&mut self) -> Result<()> {
        // Any name does: what is asked is what lies over the list.
        let nobody = Name::new("-")?;
        let mut shown = Sought::default();
        for _ in 0..LOOKS {
            self.does("its Wi-Fi settings", script::SETTINGS, SHORT)?;
            self.shell.pause(BETWEEN)?;
            shown = self.settings(&nobody)?;
            if shown.over() == Over::Nothing {
                return Ok(());
            }
            self.does("to close a window over the list", script::BACK, SHORT)?;
            self.shell.pause(BETWEEN)?;
        }
        Err(format!(
            "a window lies over the phone's list of networks and does not close; the last look found {shown:?}"
        ))
    }

    /// Where its Wi-Fi is.
    ///
    /// # Errors
    /// It did not say.
    pub fn state(&mut self) -> Result<PhoneWifi> {
        let owed = self.ledger.read()?;
        self.asks(&owed)
    }

    /// The country whose rules its Wi-Fi goes by.
    ///
    /// # Errors
    /// The phone does not say it.
    pub fn country(&mut self) -> Result<PhoneCountry> {
        answer::country(&self.does("its country", script::COUNTRY, SHORT)?)
    }

    /// Whether its radio hears the network `name`, by a scan that it makes now.
    ///
    /// # Errors
    /// It made none, or did not tell of it.
    pub fn hears(&mut self, name: &Name) -> Result<PhoneHears> {
        answer::hears(&self.does("what its radio hears", &script::hears(name), SCREEN)?)
    }

    /// Its Wi-Fi goes off and on again.
    ///
    /// # Errors
    /// The phone refused, or its Wi-Fi was not on again in time: then it may be off.
    pub fn restart_wifi(&mut self) -> Result<()> {
        self.does("to switch its Wi-Fi off", script::WIFI_OFF, SHORT)?;
        self.shell.pause(BETWEEN)?;
        self.does("to switch its Wi-Fi on", script::WIFI_ON, SHORT)?;
        for _ in 0..LOOKS {
            self.shell.pause(BETWEEN)?;
            if self.state()? != PhoneWifi::Off {
                return Ok(());
            }
        }
        Err("the phone's Wi-Fi was switched on and does not say so: it may be off".to_owned())
    }

    /// Join the network `name` by the settings, as a person does, and wait for an address.
    ///
    /// # Errors
    /// Where it stopped. The network may be saved by then: it is owed.
    pub fn join(&mut self, name: &Name, passphrase: Option<&Passphrase>) -> Result<PhoneJoined> {
        let mut owed = self.ledger.read()?;
        if !owed.networks.iter().any(|known| known == name.as_str()) {
            owed.networks.push(name.as_str().to_owned());
            self.ledger.write(&owed)?;
        }
        let joined = self.joins(name, passphrase, &owed);
        // Its dialog may have come behind the last look, and would lie there for whoever comes next.
        match (joined, self.ends_clear()) {
            (Ok(joined), Ok(())) => Ok(joined),
            (Err(why), Ok(())) | (Ok(_), Err(why)) => Err(why),
            (Err(why), Err(left)) => Err(format!("{why}; {left}")),
        }
    }

    /// The same as [`Self::clears`], by the word of the one that ends.
    fn ends_clear(&mut self) -> Result<()> {
        self.clears()
            .map_err(|why| format!("behind the joining: {why}"))
    }

    fn joins(
        &mut self,
        name: &Name,
        passphrase: Option<&Passphrase>,
        owed: &Owed,
    ) -> Result<PhoneJoined> {
        self.clears()?;
        let began = self.shell.now();
        let mut left = TAPS;
        let mut typed = false;
        let mut closed = 0_u32;
        let mut tapped: Option<Duration> = None;
        let (mut taps, mut shown) = (Vec::new(), Sought::default());
        while self.shell.now().saturating_sub(began) < JOINS {
            if let PhoneWifi::Ours(link) = self.asks(owed)?
                && link.ssid == name.as_str()
                && link.address.is_some()
            {
                let took = self.shell.now().saturating_sub(tapped.unwrap_or(began));
                return Ok(PhoneJoined {
                    link,
                    took_ms: u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
                });
            }
            let sought = if typed {
                // It joins now; a dialog that comes again says that the passphrase was refused.
                Sought::default()
            } else {
                self.settings(name)?
            };
            shown = sought;
            if tapped.is_some() {
                is_not_refused(sought)?;
            }
            match (sought.key, passphrase) {
                // The list moves as networks come and go, and a tap may have met another's row: nothing is typed
                // where our name does not stand.
                (Some(_), _) if sought.named.is_none() => {
                    self.does("to close another's dialog", script::BACK, SHORT)?;
                    tapped = None;
                    closed = closed.saturating_add(1);
                }
                (Some(key), Some(passphrase)) => {
                    self.types(name, key, passphrase)?;
                    typed = true;
                }
                (Some(_), None) => {
                    return Err("the phone asks for a passphrase of our open network".to_owned());
                }
                // A network that the phone has saved asks for nothing: it gets time to join before it is tapped again.
                (None, _)
                    if !typed
                        && left > 0
                        && tapped.is_none_or(|at| self.shell.now().saturating_sub(at) >= RESTS) =>
                {
                    let row = self.finds(name)?;
                    self.does("a tap on our network", &script::tap(row.middle()), SHORT)?;
                    taps.push(row);
                    left = left.saturating_sub(1);
                    tapped = Some(self.shell.now());
                }
                (None, _) => {}
            }
            self.shell.pause(BETWEEN)?;
        }
        if typed {
            let sought = self.settings(name)?;
            is_not_refused(sought)?;
        }
        Err(format!(
            "the phone has no address of our network in {} s ({}; dialogs closed that did not name it: \
             {closed}; taps on our row at {taps:?}; then the screen had {shown:?})",
            JOINS.as_secs(),
            if typed {
                "the passphrase was typed"
            } else {
                "nothing was typed"
            }
        ))
    }

    /// `count` pings to `address`.
    ///
    /// # Errors
    /// They were not sent.
    pub fn ping(&mut self, address: Ipv4Addr, count: EchoCount) -> Result<PhoneEchoes> {
        let wait = SHORT.saturating_add(Duration::from_secs(count.get().into()));
        answer::echoes(
            &self.does("a ping", &script::ping(address, count), wait)?,
            count,
        )
    }

    /// Forget the network `name`, which the phone was given.
    ///
    /// # Errors
    /// It was not, or it is still there.
    pub fn forget(&mut self, name: &Name) -> Result<()> {
        let mut owed = self.ledger.read()?;
        if !owed.networks.iter().any(|known| known == name.as_str()) {
            return Err("the phone was given no such network".to_owned());
        }
        self.forgets(name)?;
        owed.networks.retain(|known| known != name.as_str());
        self.ledger.write(&owed)
    }

    /// Its end state: nothing of ours is on it. A phone that has nothing is not asked, there or not.
    ///
    /// # Errors
    /// What is left.
    pub fn settle(&mut self) -> Result<()> {
        let mut owed = self.ledger.read()?;
        if owed.is_nothing() {
            return Ok(());
        }
        let cleared = self.clears();
        while let Some(name) = owed.networks.last() {
            self.forgets(&Name::new(name)?)
                .map_err(|why| format!("the phone may still have our network `{name}`: {why}"))?;
            owed.networks.pop();
            self.ledger.write(&owed)?;
        }
        cleared
    }

    /// Run `script`, by which the phone is asked for `what`.
    fn does(&mut self, what: &str, script: &str, wait: Duration) -> Result<String> {
        self.shell
            .run(script, wait)
            .map_err(|why| format!("the phone was asked: {what}: {why}"))
    }

    fn asks(&mut self, owed: &Owed) -> Result<PhoneWifi> {
        let ours = owed
            .networks
            .iter()
            .map(|name| Name::new(name))
            .collect::<Result<Vec<_>>>()?;
        answer::state(
            &self.does("its Wi-Fi state", &script::state(&ours), SHORT)?,
            &ours,
        )
    }

    /// The network `name` goes from the phone's saved ones, if it is there. Its number is read in that moment: a
    /// phone that started again gives the numbers anew, and one that was kept may be somebody else's by then.
    fn forgets(&mut self, name: &Name) -> Result<()> {
        for _ in 0..FORGETS {
            let saved = self.does("the number of our network", &script::saved(name), SHORT)?;
            let Some(number) = answer::saved(&saved)? else {
                return Ok(());
            };
            self.does("to forget our network", &script::forget(number), SHORT)?;
            self.shell.pause(BETWEEN)?;
        }
        Err("the phone does not forget it".to_owned())
    }

    /// The settings, once they are in front.
    fn settings(&mut self, name: &Name) -> Result<Sought> {
        for _ in 0..LOOKS {
            match answer::screen(&self.does(
                "what is on its screen",
                &script::look(name),
                SCREEN,
            )?)? {
                Screen::Settings(sought) => return Ok(sought),
                Screen::Elsewhere => self.shell.pause(BETWEEN)?,
            }
        }
        Err(
            "the phone does not show its Wi-Fi settings: it is locked, or something lies before \
             them; its owner unlocks it"
                .to_owned(),
        )
    }

    /// The row of the network `name`, down the list and up again, once it rests where a tap meets it.
    fn finds(&mut self, name: &Name) -> Result<answer::Bounds> {
        let (mut shown, mut covered) = (Sought::default(), 0_u32);
        let mut before = None;
        for draw in 0..DRAWS {
            let sought = self.settings(name)?;
            shown = sought;
            if sought.over() == Over::Nothing {
                covered = 0;
            } else {
                // One that is on its way in or out is none yet.
                covered = covered.saturating_add(1);
                if covered == LOOKS {
                    self.clears()?;
                }
            }
            // A list that was drawn rolls on for a while.
            let row = sought.open();
            if let Some(row) = row
                && before == Some(row)
            {
                return Ok(row);
            }
            before = row;
            if let (None, Some(list)) = (row, sought.list) {
                let (low, high) = (list.at(3, 4), list.at(1, 4));
                let middle = list.at(1, 2);
                let (from, to) = match sought.row {
                    // In sight, and under the title or at the lower edge.
                    Some(row) if row.middle().y < middle.y => (high, middle),
                    Some(_) => (low, middle),
                    // Five down, five up.
                    None if draw % 10 < 5 => (low, high),
                    None => (high, low),
                };
                self.does("to draw the list", &script::draw(from, to), SHORT)?;
            }
            self.shell.pause(BETWEEN)?;
        }
        Err(format!(
            "the phone's list does not show our network; the last look found {shown:?}"
        ))
    }

    /// The passphrase goes into the dialog of our network, and the dialog is answered.
    fn types(&mut self, name: &Name, key: answer::Bounds, passphrase: &Passphrase) -> Result<()> {
        self.does("a tap on the passphrase", &script::tap(key.middle()), SHORT)?;
        self.does("the passphrase", &script::typed(passphrase), SHORT)?;
        // The keyboard moved the dialog: its button is looked for anew.
        match self.settings(name)?.join {
            Some(join) => self.does(
                "a tap on the dialog's button",
                &script::tap(join.middle()),
                SHORT,
            ),
            None => self.does("an answer to the dialog", script::ENTER, SHORT),
        }
        .map(drop)
    }
}

/// The phone's word that our network refused it is the error.
fn is_not_refused(sought: Sought) -> Result<()> {
    match sought.over() {
        Over::Refusal => Err("the phone says that our network refused it".to_owned()),
        Over::Nothing | Over::Key | Over::Another => Ok(()),
    }
}

#[cfg(test)]
mod tests;
