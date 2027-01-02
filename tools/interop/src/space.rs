//! A network space of the run's own, without root: a simulated radio of the kernel's, and `hostapd` or `wpa_supplicant` on it.
//! All of it goes with the space.

use std::fs::{self, File};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::hwsim::{Medium, radio_of};
use crate::native::Word as _;
use crate::numbers::{OURS, THEIRS};

/// Start this program once more in a space of its own, where it is root over nothing but that space: with `arguments`. If this
/// one ends, whatever ends it, the space and all in it goes too.
pub fn inside(arguments: &[&str]) -> Result<Command, String> {
    let own = std::env::current_exe().map_err(|error| format!("this program: {error}"))?;
    let mut command = Command::new("unshare");
    command
        .args([
            "--map-root-user",
            "--net",
            "--mount",
            "--pid",
            "--mount-proc",
            "--fork",
            "--kill-child",
            "--",
        ])
        .arg(own)
        .args(arguments)
        .stdin(Stdio::null());
    Ok(command)
}

/// The next process of this space has the number behind `number`, which no other space has near it.
///
/// A space counts its processes from one on, so the programs of two would have the same numbers, and with them the same
/// netlink ports. As one ends, the kernel ends the connections of every radio whose owner had its port, whatever the space.
///
/// SOURCE: Linux v6.12, `net/wireless/nl80211.c`, `nl80211_netlink_notify`, and `mac80211_hwsim.c`, `remove_user_radios`:
/// each compares the port alone. Seen 2027-01-02: of three runs side by side two lost their links as the third ended.
pub fn counts_from(number: u32) -> Result<(), String> {
    let of = "/proc/sys/kernel/ns_last_pid";
    fs::write(of, number.to_string()).map_err(|error| format!("{of}: {error}"))
}

/// Run `program` to its end.
fn run(program: &str, arguments: &[&str]) -> Result<(), String> {
    let output = Command::new(program)
        .args(arguments)
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    Err(format!(
        "{program} {}: {}",
        arguments.join(" "),
        said.trim()
    ))
}

/// A radio of the kernel's in this space.
pub struct Radio {
    interface: String,
    /// The address of its interface, by which its frames go.
    pub address: [u8; 6],
    /// By which the simulator knows it.
    pub in_the_simulator: Vec<u8>,
}

impl Radio {
    /// Make it in `medium`, by a `name` that no other on this computer has.
    pub fn new(medium: &mut Medium, name: &str) -> Result<Self, String> {
        // What the system's `/sys` shows is of another space.
        run("mount", &["-t", "sysfs", "sysfs", "/sys"])?;
        let radio = Self::made(medium, name)?;
        run("ip", &["link", "set", "lo", "up"])?;
        let interface = &radio.interface;
        let own = format!("{THEIRS}/24");
        run(
            "ip",
            &["address", "add", &own, "broadcast", "+", "dev", interface],
        )?;
        Ok(radio)
    }

    /// Make one more beside the first, by a `name` of its own: it has no address of the network's, and is at `address` on the air.
    pub fn second(medium: &mut Medium, name: &str, address: [u8; 6]) -> Result<Self, String> {
        let made = Self::made(medium, name)?;
        let link = written(address);
        run("ip", &["link", "set", &made.interface, "address", &link])?;
        Ok(Self { address, ..made })
    }

    fn made(medium: &mut Medium, name: &str) -> Result<Self, String> {
        let before = interfaces()?;
        medium.new_radio(name)?;
        switched_on(name)?;
        let mut new = interfaces()?;
        new.retain(|name| !before.contains(name));
        let [interface] = <[String; 1]>::try_from(new)
            .map_err(|others| format!("one new radio is expected in this space: {others:?}"))?;
        let of = Path::new("/sys/class/net").join(&interface).join("address");
        let text = fs::read_to_string(&of).map_err(|error| format!("{}: {error}", of.display()))?;
        let address = address(text.trim()).ok_or("the radio's address is none")?;
        Ok(Self {
            interface,
            address,
            in_the_simulator: radio_of(address),
        })
    }

    /// Our side is at `address`, which nobody asks for over the air. Behind the interface's start, which forgets it.
    pub fn knows(&self, address: [u8; 6]) -> Result<(), String> {
        let link = written(address);
        let ours = OURS.to_string();
        run(
            "ip",
            &[
                "neighbour",
                "replace",
                &ours,
                "lladdr",
                &link,
                "nud",
                "permanent",
                "dev",
                &self.interface,
            ],
        )
    }
}

fn address(text: &str) -> Option<[u8; 6]> {
    let mut octets = text.split(':').map(|octet| u8::from_str_radix(octet, 16));
    let mut address = [0; 6];
    for octet in &mut address {
        *octet = octets.next()?.ok()?;
    }
    octets.next().is_none().then_some(address)
}

/// `address` as the programs write one.
pub fn written(address: [u8; 6]) -> String {
    address.map(|octet| format!("{octet:02x}")).join(":")
}

/// The radios' interfaces: those of this space that are neither the loop nor the simulator's own.
fn interfaces() -> Result<Vec<String>, String> {
    let entries = fs::read_dir("/sys/class/net").map_err(|error| error.to_string())?;
    let names = entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok());
    Ok(names
        .filter(|name| name != "lo" && !name.starts_with("hwsim"))
        .collect())
}

/// Switch the radio `name` on. A new one is born as the computer's switch for its radios stands, and that one is of the
/// laboratory's Wi-Fi too: so this one alone is asked for, by its number, and none at all where that is not known for sure.
fn switched_on(name: &str) -> Result<(), String> {
    let switches = fs::read_dir("/sys/class/rfkill").map_err(|error| error.to_string())?;
    let numbers: Vec<u32> = switches
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let is = fs::read_to_string(entry.path().join("name")).ok()?;
            let number = entry.file_name().into_string().ok()?;
            (is.trim() == name).then(|| number.strip_prefix("rfkill")?.parse().ok())?
        })
        .collect();
    let [number] = numbers[..] else {
        return Err(format!(
            "the switch of the radio {name} is not known for sure ({numbers:?}), and no other is touched"
        ));
    };
    // SOURCE: Linux v6.12, `include/uapi/linux/rfkill.h`, `struct rfkill_event`: the number, the type (1, WLAN), the operation
    // (2, a change of this one; 3 is of all), and that it is not blocked.
    let mut event = number.octets().to_vec();
    event.extend([1, 2, 0, 0]);
    let mut switch = File::options()
        .write(true)
        .open("/dev/rfkill")
        .map_err(|error| format!("/dev/rfkill: {error}"))?;
    switch
        .write_all(&event)
        .map_err(|error| format!("/dev/rfkill: {error}"))
}

/// A program of the other side's, with what it says.
pub struct Program {
    child: Child,
    log: File,
    directory: PathBuf,
    interface: String,
    /// The last line, as far as it came.
    rest: String,
}

impl Drop for Program {
    fn drop(&mut self) {
        // It may have ended by itself.
        drop(self.child.kill());
        drop(self.child.wait());
    }
}

impl Program {
    /// Start `program` by `configuration` in `directory`, which is the run's own.
    pub fn new(
        radio: &Radio,
        (program, arguments): (&Path, &[&str]),
        directory: &Path,
        configuration: &str,
    ) -> Result<Self, String> {
        let io = |error: std::io::Error| format!("{}: {error}", program.display());
        let file = directory.join("configuration");
        let control = directory.join("control");
        let whole = format!("ctrl_interface={}\n{configuration}", control.display());
        fs::write(&file, whole.replace("{interface}", &radio.interface)).map_err(io)?;
        let log = directory.join("log");
        let writes = File::create(&log).map_err(io)?;
        let arguments = arguments
            .iter()
            .map(|argument| argument.replace("{interface}", &radio.interface));
        let child = Command::new(program)
            .args(arguments)
            .arg(&file)
            .stdin(Stdio::null())
            .stderr(writes.try_clone().map_err(io)?)
            .stdout(writes)
            .spawn()
            .map_err(io)?;
        Ok(Self {
            child,
            log: File::open(&log).map_err(io)?,
            directory: directory.to_owned(),
            interface: radio.interface.clone(),
            rest: String::new(),
        })
    }

    /// The whole lines that it said since this was asked last.
    pub fn says(&mut self) -> Vec<String> {
        // The file grows behind the place that was read last.
        let at = self.log.stream_position().unwrap_or(0);
        let _stays = self.log.seek(SeekFrom::Start(at));
        let mut octets = Vec::new();
        let _read = self.log.read_to_end(&mut octets);
        self.rest.push_str(&String::from_utf8_lossy(&octets));
        let Some(end) = self.rest.rfind('\n') else {
            return Vec::new();
        };
        let rest = self.rest.split_off(end.saturating_add(1));
        let whole = core::mem::replace(&mut self.rest, rest);
        whole.lines().map(str::to_owned).collect()
    }

    /// Give it a command by its control socket: what it answers.
    pub fn commands(&self, command: &str) -> Result<String, String> {
        let io = |error: std::io::Error| format!("the control socket, {command}: {error}");
        let own = self.directory.join("asks");
        drop(fs::remove_file(&own));
        let socket = UnixDatagram::bind(&own).map_err(io)?;
        socket
            .connect(self.directory.join("control").join(&self.interface))
            .map_err(io)?;
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .map_err(io)?;
        socket.send(command.as_bytes()).map_err(io)?;
        let mut octets = [0; 4_096];
        let length = socket.recv(&mut octets).map_err(io)?;
        Ok(String::from_utf8_lossy(octets.get(..length).unwrap_or(&[])).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_six_octets() {
        assert_eq!(address("02:00:00:00:0a:00"), Some([2, 0, 0, 0, 10, 0]));
        for none in ["02:00:00:00:0a", "02:00:00:00:0a:00:01", "zz:0:0:0:0:0", ""] {
            assert_eq!(address(none), None, "{none}");
        }
    }
}
