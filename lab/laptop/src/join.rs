//! The laptop as the client of an access point, by [`oer_lab_station`]. It joins on the interface that the stand file
//! names, made anew: the host's NetworkManager leaves that name alone.

use core::net::Ipv4Addr;
use std::path::Path;
use std::time::{Duration, Instant};

use oer_host_os_process::deadline::Deadline;
use oer_host_os_process::ending::Outcome;
use oer_lab_capture::{Machine, quote};
use oer_lab_records::router::EchoCount;
use oer_lab_records::station::{StationLeft, StationTried};
use oer_lab_station::client::{self, Client, Member, Place, Routing};
use oer_lab_station::ping::{self, Ping};

use crate::Result;
use crate::radio::Radio;

impl<M: Machine> Radio<M> {
    /// Where the client is, its addresses by the program `dhcp`, a word of the shell.
    pub(crate) fn place(&self, dhcp: String) -> Place {
        Place {
            phy: self.phy(),
            interface: self.interface.clone(),
            directory: format!("{}/client", self.state),
            dhcp,
            routing: Routing::Apart,
        }
    }

    /// Be `client` until `member` is cancelled, its address by the program `udhcpc`.
    ///
    /// # Errors
    /// It did not join or stay, or something of it is left, which the settling takes away.
    pub fn join(
        &mut self,
        client: &Client,
        udhcpc: &Path,
        member: &mut impl Member,
    ) -> Result<StationLeft> {
        self.take()?;
        let dhcp = udhcpc
            .to_str()
            .ok_or("the program's place is no text")
            .map_err(str::to_owned)
            .and_then(quote)?;
        let place = self.place(dhcp);
        client::join(&mut self.machine, &place, client, member)
    }

    /// Try for `lasts` to be `client`, or until `cancelled`: it may be refused, and asks for no address.
    ///
    /// # Errors
    /// Its program did not run, or something of it is left, which the settling takes away.
    pub fn try_to_join(
        &mut self,
        client: &Client,
        lasts: Duration,
        cancelled: impl Fn() -> bool,
    ) -> Result<StationTried> {
        self.take()?;
        let place = self.place(String::new());
        client::tries(&mut self.machine, &place, client, lasts, cancelled)
    }

    /// `count` echoes to `address` from the laptop's address on its radio, and so by the radio.
    ///
    /// # Errors
    /// It has none, being in no network, or `ping` did not run. A lost echo is the report's.
    pub fn ping(&mut self, address: Ipv4Addr, count: EchoCount) -> Result<Ping> {
        let own = self.machine.run(&format!(
            "ip -4 -o address show dev {} 2>/dev/null || true\n",
            self.interface
        ))?;
        let own = own
            .split_whitespace()
            .nth(3)
            .and_then(|own| own.split_once('/')?.0.parse().ok())
            .ok_or("the laptop's radio has no address: it is in no network")?;
        let script = format!(
            "{}\ntest $? -le 1\n",
            ping::script(address, count, Some(own))
        );
        let captured = self
            .machine
            .start(&script)?
            .wait_with_output_or_end(Deadline::after(
                Instant::now(),
                ping::series(count, ping::ECHO_SPARE),
            ))
            .map_err(|error| format!("cannot read the output of ping: {error}"))?;
        match captured.answer {
            Ok(Outcome::Exited(status)) if status.success() => {}
            Ok(ended) => return Err(format!("ping did not run: {ended:?}")),
            Err(error) => return Err(format!("ping did not end: {error}")),
        }
        String::from_utf8(captured.stdout.bytes)
            .map_err(|_| "the answer of ping is no text".to_owned())
            .and_then(|text| ping::parse(&text).map_err(|error| error.to_string()))
    }
}
