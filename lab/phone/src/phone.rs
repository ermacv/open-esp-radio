//! The phone's operations, its grant and its end state.

use std::net::Ipv4Addr;
use std::time::Duration;

use oer_lab_records::phone::{PhoneEchoes, PhoneJoined, PhoneWifi};
use oer_lab_records::router::EchoCount;

use crate::Result;
use crate::adb::Shell;
use crate::answer::{self, Screen, Sought};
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
/// From the tap on a network until the phone has its address.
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
        self.does("its Wi-Fi settings", script::SETTINGS, SHORT)?;
        // Any name does: what is asked is whether the settings are in front.
        let nobody = Name::new("-")?;
        self.settings(&nobody).map(drop)
    }

    /// Where its Wi-Fi is.
    ///
    /// # Errors
    /// It did not say.
    pub fn state(&mut self) -> Result<PhoneWifi> {
        let owed = self.ledger.read()?;
        self.asks(&owed)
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
        self.does("its Wi-Fi settings", script::SETTINGS, SHORT)?;
        let row = self.finds(name)?;
        self.does("a tap on our network", &script::tap(row.middle()), SHORT)?;
        let began = self.shell.now();
        if let Some(passphrase) = passphrase {
            self.types(name, passphrase)?;
        }
        while self.shell.now().saturating_sub(began) < JOINS {
            if let PhoneWifi::Ours(link) = self.asks(&owed)?
                && link.ssid == name.as_str()
                && link.address.is_some()
            {
                let took = self.shell.now().saturating_sub(began);
                return Ok(PhoneJoined {
                    link,
                    took_ms: u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
                });
            }
            self.shell.pause(BETWEEN)?;
        }
        Err(format!(
            "the phone has no address of our network in {} s",
            JOINS.as_secs()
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
        while let Some(name) = owed.networks.last() {
            self.forgets(&Name::new(name)?)
                .map_err(|why| format!("the phone may still have our network `{name}`: {why}"))?;
            owed.networks.pop();
            self.ledger.write(&owed)?;
        }
        Ok(())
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

    /// The row of the network `name`, down the list and up again.
    fn finds(&mut self, name: &Name) -> Result<answer::Bounds> {
        for draw in 0..DRAWS {
            let sought = self.settings(name)?;
            if let Some(row) = sought.row {
                return Ok(row);
            }
            if let Some(list) = sought.list {
                let (low, high) = (list.at(3, 4), list.at(1, 4));
                // Five down, five up.
                let (from, to) = if draw % 10 < 5 {
                    (low, high)
                } else {
                    (high, low)
                };
                self.does("to draw the list", &script::draw(from, to), SHORT)?;
            }
            self.shell.pause(BETWEEN)?;
        }
        Err("the phone's list does not show our network".to_owned())
    }

    /// The passphrase goes into the dialog that the tap opened, and the dialog is answered.
    fn types(&mut self, name: &Name, passphrase: &Passphrase) -> Result<()> {
        for _ in 0..LOOKS {
            let Some(key) = self.settings(name)?.key else {
                self.shell.pause(BETWEEN)?;
                continue;
            };
            self.does("a tap on the passphrase", &script::tap(key.middle()), SHORT)?;
            self.does("the passphrase", &script::typed(passphrase), SHORT)?;
            // The keyboard moved the dialog: its button is looked for anew.
            return match self.settings(name)?.join {
                Some(join) => self.does(
                    "a tap on the dialog's button",
                    &script::tap(join.middle()),
                    SHORT,
                ),
                None => self.does("an answer to the dialog", script::ENTER, SHORT),
            }
            .map(drop);
        }
        Err("the phone does not ask for the passphrase".to_owned())
    }
}

#[cfg(test)]
mod tests;
