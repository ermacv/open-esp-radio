//! The laptop as an access point: our `hostapd` and the DHCP server of its network. Both are children of the service,
//! which end with it.
//!
//! It serves on the interface that the stand file names, made anew: the host's NetworkManager leaves that name alone
//! (`lab/router/stand/networkmanager`), and takes one of any other name for itself.

use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use oer_lab_capture::{Machine, quote};
use oer_lab_records::laptop::{
    LaptopBeacons, LaptopNetwork, LaptopServed, PROTECTED_BSSID, SERVED_ADDRESS,
};
use oer_lab_records::router::RouterChannelWidth;
use oer_lab_station::serve::{Served, width};

use crate::Result;
use crate::radio::Radio;

/// How long the network may take to come up: `hostapd` looks for others first, over every channel.
const UP: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(100);

/// The program's line of its state, or of a station.
fn says(line: &str, interface: &str, what: &str) -> bool {
    line.trim()
        .strip_prefix(interface)
        .and_then(|rest| rest.strip_prefix(": "))
        .is_some_and(|rest| rest.starts_with(what))
}

impl<M: Machine> Radio<M> {
    /// Serve `served` by the program `hostapd` until `cancelled`: `ready` is called once it is on the air. The radio is
    /// taken before; its settling removes what is left.
    ///
    /// # Errors
    /// The network did not come up, or it ended by itself.
    pub fn serve(
        &mut self,
        served: &Served,
        hostapd: &Path,
        ready: impl FnOnce(),
        cancelled: impl Fn() -> bool,
    ) -> Result<LaptopServed> {
        self.take()?;
        let hostapd = hostapd
            .to_str()
            .ok_or("the program's place is no text")
            .map_err(str::to_owned)
            .and_then(quote)?;
        let mut program = self.machine.start(&self.serve_script(served, &hostapd))?;
        let output = program
            .take_stdout()
            .ok_or("hostapd has no output")
            .map_err(str::to_owned)?;
        let joins = Arc::new(AtomicU32::new(0));
        let (up, comes) = mpsc::sync_channel(1);
        let last = Arc::new(Mutex::new(String::new()));
        let kept = Arc::clone(&last);
        let counted = Arc::clone(&joins);
        let interface = self.interface.clone();
        // It ends with the program's output.
        std::thread::spawn(move || {
            for line in BufReader::new(output)
                .lines()
                .map_while(core::result::Result::ok)
            {
                if says(&line, &interface, "AP-ENABLED") {
                    // One that came up again tells nobody.
                    let _told: core::result::Result<(), _> = up.try_send(());
                } else if says(&line, &interface, "AP-STA-CONNECTED") {
                    counted.fetch_add(1, Ordering::SeqCst);
                } else {
                    // What it says before the network is up is why it did not come. Later lines name stations.
                    *kept.lock().unwrap_or_else(PoisonError::into_inner) = line;
                }
            }
        });
        let ends = |child: &mut oer_host_os_process::owned::Child, why: String| match child.stop() {
            Ok(_) => why,
            Err(error) => format!("{why}; hostapd did not end: {error}"),
        };
        if comes.recv_timeout(UP).is_err() {
            let last = last.lock().unwrap_or_else(PoisonError::into_inner).clone();
            return Err(ends(
                &mut program,
                format!("hostapd did not bring the network up; it said last: {last}"),
            ));
        }
        let serves = self.serves(served, &mut program, ready, cancelled);
        match (serves, program.stop()) {
            (Ok((began, ended)), Ok(_)) => Ok(LaptopServed {
                began,
                ended,
                joins: joins.load(Ordering::SeqCst),
            }),
            (Err(why), Ok(_)) => Err(why),
            (Ok(_), Err(error)) => Err(format!("hostapd did not end: {error}")),
            (Err(why), Err(error)) => Err(format!("{why}; hostapd did not end: {error}")),
        }
    }

    /// From the network's first beacon on.
    fn serves(
        &mut self,
        served: &Served,
        program: &mut oer_host_os_process::owned::Child,
        ready: impl FnOnce(),
        cancelled: impl Fn() -> bool,
    ) -> Result<(RouterChannelWidth, RouterChannelWidth)> {
        let began = self.width()?;
        let mut addresses = match served.network() {
            LaptopNetwork::Dsss => None,
            LaptopNetwork::Ht { .. } => Some(self.machine.start(&self.addresses_script())?),
        };
        ready();
        while !cancelled() {
            if let Some(status) = program.try_wait().map_err(|error| error.to_string())? {
                return Err(format!("hostapd ended by itself: {status}"));
            }
            if let Some(addresses) = &mut addresses
                && let Some(status) = addresses.try_wait().map_err(|error| error.to_string())?
            {
                return Err(format!(
                    "the network's DHCP server ended by itself: {status}"
                ));
            }
            std::thread::sleep(POLL);
        }
        let ended = self.width()?;
        if let Some(mut addresses) = addresses {
            addresses
                .stop()
                .map_err(|error| format!("the network's DHCP server did not end: {error}"))?;
        }
        Ok((began, ended))
    }

    /// How wide the network is, by the radio.
    fn width(&mut self) -> Result<RouterChannelWidth> {
        let line = self.machine.run(&format!(
            "iw dev {} info | grep '^[[:space:]]*channel '
",
            self.interface
        ))?;
        width(&line)
    }

    /// `hostapd` over a file of its own, which only this user reads and which is gone with the settling.
    fn serve_script(&self, served: &Served, hostapd: &str) -> String {
        format!(
            "set -e\n{phy}\numask 077\nrm -rf {state}/served\nmkdir {state}/served\n\
             cat > {state}/served/hostapd.conf <<'OER_HOSTAPD'\n{file}OER_HOSTAPD\n\
             iw phy \"$phy\" interface add {interface} type managed addr {address}\n\
             exec stdbuf -oL {hostapd} {state}/served/hostapd.conf\n",
            phy = self.phy(),
            state = self.state,
            file = served.configuration(&self.interface),
            interface = self.interface,
            address = match served.network() {
                LaptopNetwork::Ht {
                    beacons: LaptopBeacons::Protected,
                    ..
                } => PROTECTED_BSSID,
                LaptopNetwork::Ht { .. } | LaptopNetwork::Dsss =>
                    "\"$(cat /sys/class/ieee80211/\"$phy\"/macaddress)\"",
            },
        )
    }

    /// It says nothing to a station that asks for an address it never gave, as a server that has no record of it has to
    /// (RFC 2131, 4.3.2): most networks a station comes to do the same. The router's server refuses one.
    fn addresses_script(&self) -> String {
        let [a, b, c, _] = SERVED_ADDRESS.octets();
        format!(
            "set -e\nip address add {SERVED_ADDRESS}/24 dev {interface}\n\
             exec dnsmasq --keep-in-foreground --conf-file=/dev/null --port=0 --interface={interface} --bind-interfaces \
             --dhcp-range={a}.{b}.{c}.100,{a}.{b}.{c}.199,1h --dhcp-leasefile={state}/served/leases \
             --pid-file= --log-facility=/dev/null\n",
            state = self.state,
            interface = self.interface,
        )
    }
}

#[cfg(test)]
mod tests;
