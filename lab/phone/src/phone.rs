//! The phone's operations, its grant and its end state.

use std::net::Ipv4Addr;
use std::time::Duration;

use oer_lab_records::phone::{
    PhoneCountry, PhoneEchoes, PhoneFound, PhoneHears, PhoneJoined, PhoneWifi,
};
use oer_lab_records::router::EchoCount;

use crate::Result;
use crate::adb::Shell;
use crate::answer;
use crate::owed::{Ledger, Owed};
use crate::script::{self, Key, Name};

/// How long a script may take that does one thing.
const SHORT: Duration = Duration::from_secs(10);
/// How long it may look for a name that nobody has.
const LOOKS_UP: Duration = Duration::from_secs(40);
/// How long a scan of its radio may take, and the list behind it.
const SCAN: Duration = Duration::from_secs(20);
/// Between two looks.
const BETWEEN: Duration = Duration::from_secs(1);
/// How many looks its Wi-Fi may take to be on.
const LOOKS: u32 = 5;
/// From the offer of a network until the phone has its address.
const JOINS: Duration = Duration::from_secs(60);
/// How long a scan stands before the next: a network that was started just now is not heard of at once.
const SCANS: Duration = Duration::from_secs(10);
/// How often an offer is taken back before that is a failure.
const WITHDRAWS: u32 = 5;

pub struct Phone<S> {
    shell: S,
    ledger: Ledger,
}

impl<S: Shell> Phone<S> {
    pub const fn new(shell: S, ledger: Ledger) -> Self {
        Self { shell, ledger }
    }

    /// It is there and allows this computer, and its Wi-Fi is on.
    ///
    /// # Errors
    /// What its owner has to do.
    pub fn is_ready(&mut self) -> Result<()> {
        match self.state()? {
            PhoneWifi::Off => self.wifi_on(),
            PhoneWifi::Nowhere | PhoneWifi::Another | PhoneWifi::Ours(_) => Ok(()),
        }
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
        answer::hears(&self.does("what its radio hears", &script::hears(name), SCAN)?)
    }

    /// Its Wi-Fi goes off and on again.
    ///
    /// # Errors
    /// The phone refused, or its Wi-Fi was not on again in time: then it may be off.
    pub fn restart_wifi(&mut self) -> Result<()> {
        self.does("to switch its Wi-Fi off", script::WIFI_OFF, SHORT)?;
        self.shell.pause(BETWEEN)?;
        self.wifi_on()
    }

    fn wifi_on(&mut self) -> Result<()> {
        self.does("to switch its Wi-Fi on", script::WIFI_ON, SHORT)?;
        for _ in 0..LOOKS {
            self.shell.pause(BETWEEN)?;
            if self.state()? != PhoneWifi::Off {
                return Ok(());
            }
        }
        Err("the phone's Wi-Fi was switched on and does not say so: it may be off".to_owned())
    }

    /// Offer the phone the network `name`, which it joins by itself, and wait for an address.
    ///
    /// # Errors
    /// It did not join. The network is offered by then: it is owed.
    pub fn join(&mut self, name: &Name, key: Key<'_>) -> Result<PhoneJoined> {
        let mut owed = self.ledger.read()?;
        if !owed.networks.iter().any(|known| known == name.as_str()) {
            owed.networks.push(name.as_str().to_owned());
            self.ledger.write(&owed)?;
        }
        let began = self.shell.now();
        self.does("to join our network", &script::offer(name, key), SHORT)?;
        let mut looked = began;
        let mut last = PhoneWifi::Nowhere;
        loop {
            let now = self.shell.now();
            let took = now.saturating_sub(began);
            if took >= JOINS {
                return Err(format!(
                    "the phone has no address of our network in {} s: {}. If it asks whether it may join networks that the \
                     shell suggests, that is allowed once, on its screen",
                    JOINS.as_secs(),
                    match last {
                        PhoneWifi::Ours(_) => "it joined and has none",
                        PhoneWifi::Another => "it is on another network",
                        PhoneWifi::Nowhere => "it joined nothing",
                        PhoneWifi::Off => "its Wi-Fi is off",
                    }
                ));
            }
            last = self.asks(&owed)?;
            if let PhoneWifi::Ours(link) = &last
                && link.ssid == name.as_str()
                && link.address.is_some()
            {
                let took = self.shell.now().saturating_sub(began);
                return Ok(PhoneJoined {
                    link: link.clone(),
                    took_ms: u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
                });
            }
            if now.saturating_sub(looked) >= SCANS {
                self.does("to look for networks", script::LOOKS, SHORT)?;
                looked = now;
            }
            self.shell.pause(BETWEEN)?;
        }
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

    /// What the phone's system finds of the host `name` in the local network that it is on.
    ///
    /// # Errors
    /// It was not asked.
    pub fn find(&mut self, name: &Name) -> Result<PhoneFound> {
        answer::found(&self.does("a look for a name", &script::find(name), LOOKS_UP)?)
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

    /// The offer of the network `name` is taken back, and the phone has it no longer: it saves none that it was offered.
    fn forgets(&mut self, name: &Name) -> Result<()> {
        for _ in 0..WITHDRAWS {
            self.does("to forget our network", &script::withdraw(name), SHORT)?;
            let offers = self.does("what it is offered", &script::offered(name), SHORT)?;
            if !answer::offered(&offers)? {
                return Ok(());
            }
            self.shell.pause(BETWEEN)?;
        }
        Err("the phone does not forget it".to_owned())
    }
}

#[cfg(test)]
mod tests;
