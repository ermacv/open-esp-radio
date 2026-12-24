//! A board's hub port power through `uhubctl`, and `uhubctl`'s report, read
//! by one parser.
//!
//! Only the LAB service switches a hub port: a reset through power, the
//! power-on start of a written image and `cargo stand discover --blink`. A
//! lease runs no `uhubctl` itself.
#![forbid(unsafe_code)]

use std::time::{Duration, Instant};

use oer_portable_values_bounded::{Index, Length};

/// The switchable hub port that powers a board whose reset ladder includes
/// `power`: the hub's USB 2 location (`uhubctl --location`) and the port.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct HubPort {
    pub location: String,
    pub port: oer_lab_model::hubs::PortNumber,
}

/// What powers `board`, by its reset ladder and this host.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BoardPower {
    /// Its reset ladder has no `power` step.
    NotInLadder,
    /// Its ladder has `power`, and the switchable hub port that powers it.
    Port(HubPower),
    /// Its ladder has `power`, and why the port that powers it is unknown.
    Unknown(PortUnknown),
}

/// Why the hub port that powers a board whose ladder lists `power` is not
/// known.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PortUnknown {
    /// The board is not attached to this host.
    NotAttached,
    /// `uhubctl`'s report could not be read or parsed.
    Report(String),
    /// The hub, the stand file's hub policy or what hangs on the port
    /// refuses to switch it.
    Refused(String),
    /// Whether the board is attached, or what hangs on its port, could not
    /// be read.
    Unreadable(oer_board_device::host::Unreadable),
}

impl PortUnknown {
    /// What the stand's owner changes so the port is found.
    pub fn fix(&self) -> &'static str {
        match self {
            Self::NotAttached => "attach the board",
            Self::Report(_) => "mend uhubctl on the host",
            Self::Refused(_) => {
                "remove `power` from the board's `reset` in the stand file, or give the board \
                 a port its hub switches with nothing else on it and the hub's policy allows"
            }
            Self::Unreadable(unreadable) => unreadable.fix(),
        }
    }
}

impl std::fmt::Display for PortUnknown {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAttached => formatter.write_str("the board is not attached"),
            Self::Report(why) | Self::Refused(why) => formatter.write_str(why),
            Self::Unreadable(unreadable) => write!(formatter, "{}", unreadable.cause()),
        }
    }
}

/// What powers `board` of `stand`: no `power` step in its reset ladder; the
/// switchable hub port it is attached to, found in the sysfs of `fs`, when
/// the hub switches it and the stand's hub policy allows it; or why that
/// port is not known.
pub fn hub_port(
    parent: oer_os_process::Parent,
    fs: &dyn oer_os_files::FileSystem,
    stand: &oer_lab_model::Stand,
    board: &oer_lab_model::Board,
) -> BoardPower {
    hub_port_in(
        fs,
        std::path::Path::new(oer_board_device::boards::SYSFS_USB_DEVICES),
        || report_text(parent),
        stand,
        board,
    )
}

/// [`hub_port`] in the sysfs USB device directory `devices` of `fs`, with
/// `uhubctl`'s report from `report`, which is read only for a board whose
/// ladder lists `power` and which is attached. A sysfs that could not be
/// read is the cause, never "not attached" or a port to switch.
pub(crate) fn hub_port_in(
    fs: &dyn oer_os_files::FileSystem,
    devices: &std::path::Path,
    report: impl FnOnce() -> Result<String>,
    stand: &oer_lab_model::Stand,
    board: &oer_lab_model::Board,
) -> BoardPower {
    if !board.reset.contains(&oer_lab_model::ResetStep::Power) {
        return BoardPower::NotInLadder;
    }
    let attached = match oer_board_device::boards::find_in(fs, devices, &board.mac) {
        Ok(Some(attached)) => attached,
        Ok(None) => return BoardPower::Unknown(PortUnknown::NotAttached),
        Err(unreadable) => return BoardPower::Unknown(PortUnknown::Unreadable(unreadable)),
    };
    let report = match hubs_from(report) {
        Ok(report) => report,
        Err(error) => return BoardPower::Unknown(PortUnknown::Report(error.to_string())),
    };
    match crate::hub::power_port(fs, devices, &report, Some(stand), &attached.location) {
        Ok(port) => BoardPower::Port(HubPower::new(HubPort {
            location: port.hub,
            port: port.port,
        })),
        Err(crate::hub::Refusal::Refused(why)) => BoardPower::Unknown(PortUnknown::Refused(why)),
        Err(crate::hub::Refusal::Unreadable(unreadable)) => {
            BoardPower::Unknown(PortUnknown::Unreadable(unreadable))
        }
    }
}

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// How long a board may take to leave USB once its port is off.
const POWER_LEAVE: Duration = Duration::from_secs(5);
/// How long a board may take to come back once its port is on.
const POWER_RETURN: Duration = Duration::from_secs(10);

/// How long a port stays off where nobody asks for more: `uhubctl`'s delay
/// between the two halves of a cycle.
const OFF: Duration = Duration::from_secs(2);
/// How long `uhubctl` may take beside that delay.
const SWITCHING: Duration = Duration::from_secs(30);

/// What a hub's port is told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Switch {
    On,
    Off,
    /// Off, then on after the delay.
    Cycle,
}

impl Switch {
    /// `uhubctl`'s name of it.
    const fn name(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::Cycle => "cycle",
        }
    }
}

/// The power of one switchable hub port.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HubPower {
    pub port: HubPort,
}

impl HubPower {
    pub fn new(port: HubPort) -> Self {
        Self { port }
    }

    /// Power the port on.
    pub fn on(&self, parent: oer_os_process::Parent) -> crate::power::Result<()> {
        self.switch(parent, Switch::On, OFF)
    }

    /// Power the port off and on again.
    pub fn cycle(&self, parent: oer_os_process::Parent) -> crate::power::Result<()> {
        self.switch(parent, Switch::Cycle, OFF)
    }

    /// Power the port off for `off`, then on again: long enough for a person
    /// to see which button's light goes out.
    pub fn cycle_holding(
        &self,
        parent: oer_os_process::Parent,
        off: Duration,
    ) -> crate::power::Result<()> {
        self.switch(parent, Switch::Cycle, off)
    }

    /// Power the port off and on again while watching the board with `mac`
    /// on it. The board must leave once the port is off and come back once
    /// it is on: what the stand's own power cycles (a power-on start, the
    /// download-mode entry) require, whose outcome then shows on its own.
    pub fn cycle_observed(
        &self,
        parent: oer_os_process::Parent,
        mac: &oer_board_identity::DeviceId,
    ) -> crate::power::Result<PowerCycle> {
        observed_cycle(
            |switch| self.switch(parent, switch, OFF),
            || oer_board_device::discovery::is_attached(mac),
        )
    }

    /// [`Self::cycle_observed`], then `reset_cause` once the board returned:
    /// the proof that the port cuts the board's power. A port that only
    /// drops the board from the bus keeps it powered, and the board returns
    /// with its previous reset cause. Only the verification of a port takes
    /// it: the image a power cycle starts may switch the chip's JTAG off or
    /// reset again before the cause is read.
    pub fn prove_power_loss(
        &self,
        parent: oer_os_process::Parent,
        mac: &oer_board_identity::DeviceId,
        reset_cause: impl FnOnce() -> crate::power::Result<ResetCause>,
    ) -> crate::power::Result<PowerLoss> {
        let cycle = self.cycle_observed(parent, mac)?;
        let reset = cycle
            .returned
            .is_some()
            .then(|| reset_cause().map_err(|error| error.to_string()));
        Ok(PowerLoss { cycle, reset })
    }

    /// Tell the port `switch`; a cycle leaves it off for `off`, in whole
    /// seconds.
    fn switch(
        &self,
        parent: oer_os_process::Parent,
        switch: Switch,
        off: Duration,
    ) -> crate::power::Result<()> {
        let mut command = oer_os_process::Program::new("uhubctl");
        command
            .args(["--location", &self.port.location, "--ports"])
            .arg(self.port.port.to_string())
            .args(["--action", switch.name(), "--delay"])
            .arg(off.as_secs().to_string());
        let output = oer_os_process::output(parent, &mut command, SWITCHING.saturating_add(off))?;
        if !output.status.success() {
            return Err(format!(
                "uhubctl could not {} {} port {}: {}",
                switch.name(),
                self.port.location,
                self.port.port,
                String::from_utf8_lossy(&output.stderr).trim()
            )
            .into());
        }
        Ok(())
    }
}

/// A power cycle by `switch` (off, then on) watched through `attached`.
/// The port, once switched off, is switched on again whatever the watch
/// read; a watch that could not be read is then the fault, after the port
/// is on, and it names the cycle as done.
fn observed_cycle(
    mut switch: impl FnMut(Switch) -> crate::power::Result<()>,
    attached: impl Fn() -> std::result::Result<bool, oer_board_device::host::Unreadable>,
) -> crate::power::Result<PowerCycle> {
    let unwatched = |unreadable: oer_board_device::host::Unreadable| {
        format!(
            "the port was switched off and on again, but whether the board left USB and \
             returned could not be read: {unreadable}"
        )
    };
    switch(Switch::Off)?;
    let left = wait_until(POWER_LEAVE, || attached().map(|attached| !attached));
    // From the moment the port is told to power on.
    let started = Instant::now();
    switch(Switch::On)?;
    let left = left.map_err(unwatched)?;
    let returned = wait_until(POWER_RETURN, &attached)
        .map_err(unwatched)?
        .then(|| started.elapsed());
    Ok(PowerCycle { left, returned })
}

/// What a watched power cycle of a board's port showed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PowerCycle {
    /// The board's own USB device left once the port was off.
    pub left: bool,
    /// How long after the port was on the board came back, if it did.
    pub returned: Option<Duration>,
}

impl PowerCycle {
    /// Whether the board left USB and came back, or why not.
    pub fn verdict(self) -> std::result::Result<Duration, String> {
        match (self.left, self.returned) {
            (true, Some(after)) => Ok(after),
            (false, _) => Err(String::from(
                "the board stayed on USB while its port was off: the port does not cut its power",
            )),
            (true, None) => Err(format!(
                "the board left USB but did not return within {} s of its port's power",
                POWER_RETURN.as_secs()
            )),
        }
    }
}

/// What [`HubPower::prove_power_loss`] showed: the power cycle and why the
/// board last reset once it returned, or why that could not be read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PowerLoss {
    pub cycle: PowerCycle,
    pub reset: Option<std::result::Result<ResetCause, String>>,
}

impl PowerLoss {
    /// Whether the board lost its power and came back, or why not: leaving
    /// USB and returning is not enough, the board must read a power-on reset.
    pub fn verdict(self) -> std::result::Result<Duration, String> {
        let after = self.cycle.verdict()?;
        match self.reset {
            Some(Ok(cause)) if cause.power_on() => Ok(after),
            Some(Ok(cause)) => Err(format!(
                "the board left USB and returned, but its reset cause is {cause}, not a power-on \
                 reset: the port does not cut its power"
            )),
            Some(Err(error)) => Err(format!(
                "the board left USB and returned, but its reset cause could not be read: {error}"
            )),
            None => Err(String::from(
                "the board left USB and returned, but its reset cause was not read",
            )),
        }
    }
}

/// Where a chip holds why it last reset: one field of its platform
/// publication, resolved through the binding index, and the code of a
/// power-on reset (the value the chip profile's `[reset-cause]` names).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResetCauseField {
    /// The address of the word holding the field.
    pub address: u32,
    pub bit_offset: Index<32>,
    pub bit_width: Length<32>,
    pub power_on: u32,
}

impl ResetCauseField {
    /// The field `profile` names (`INSTANCE.REGISTER.FIELD` of the chip
    /// root), from the register model of `chip` in the repository at `root`.
    pub fn resolve(
        root: &std::path::Path,
        chip: &str,
        profile: &oer_build_chip_facts::ResetCause,
    ) -> crate::power::Result<Self> {
        let loaded = oer_build_registers_model::Chip::load(&oer_os_files::Host, root, chip)?;
        Self::of(&loaded.model, profile)
            .map_err(|error| format!("{chip}'s register model: {error}").into())
    }

    fn of(
        model: &oer_build_registers_model::chip_model::ChipModel,
        profile: &oer_build_chip_facts::ResetCause,
    ) -> std::result::Result<Self, String> {
        let (register, _) = profile
            .field
            .rsplit_once('.')
            .ok_or_else(|| format!("`{}` is not INSTANCE.REGISTER.FIELD", profile.field))?;
        let field = model
            .field(&profile.field)
            .ok_or_else(|| format!("no field {}", profile.field))?;
        let address = match model.register(register).map(|register| register.location) {
            Some(oer_build_registers_model::chip_model::Location::Mmio { address }) => {
                u32::try_from(address).map_err(|_| format!("{register} lies above 4 GiB"))?
            }
            _ => return Err(format!("no MMIO register {register}")),
        };
        let power_on = model
            .field_value(&profile.field, &profile.power_on)
            .ok_or_else(|| format!("{} has no value {}", profile.field, profile.power_on))?;
        Ok(Self {
            address,
            bit_offset: field.low,
            bit_width: field.width,
            power_on,
        })
    }

    /// The reset cause `word`, read at [`Self::address`], holds.
    pub fn cause(&self, word: u32) -> ResetCause {
        let above = 32_u32.saturating_sub(self.bit_width.to_u32());
        let mask = u32::MAX.unbounded_shr(above);
        ResetCause {
            code: (word >> self.bit_offset.to_u32()) & mask,
            power_on: self.power_on,
        }
    }
}

/// A chip's reset cause code, with the code of a power-on reset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResetCause {
    pub code: u32,
    power_on: u32,
}

impl ResetCause {
    pub fn power_on(self) -> bool {
        self.code == self.power_on
    }
}

impl std::fmt::Display for ResetCause {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{:#x}", self.code)
    }
}

/// Poll `condition` until it holds or `within` passes; a condition that
/// could not be read ends the wait with its error.
pub fn wait_until<E>(
    within: Duration,
    condition: impl Fn() -> std::result::Result<bool, E>,
) -> std::result::Result<bool, E> {
    let deadline = Instant::now() + within;
    loop {
        if condition()? {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// `uhubctl`'s report of every hub it reaches, as it printed it.
pub fn report_text(parent: oer_os_process::Parent) -> crate::power::Result<String> {
    let output = oer_os_process::output(
        parent,
        &mut oer_os_process::Program::new("uhubctl"),
        Duration::from_secs(30),
    )?;
    if !output.status.success() {
        return Err(format!(
            "uhubctl failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// `uhubctl`'s report of every hub it reaches, read by
/// `oer_lab_model::hubs::parse`.
pub fn hubs(
    parent: oer_os_process::Parent,
) -> crate::power::Result<Vec<oer_lab_model::hubs::HubStatus>> {
    hubs_from(|| report_text(parent))
}

/// The hubs of the report `read` gives, or why it could not be read or
/// parsed.
fn hubs_from(
    read: impl FnOnce() -> crate::power::Result<String>,
) -> crate::power::Result<Vec<oer_lab_model::hubs::HubStatus>> {
    let text = read().map_err(|error| format!("uhubctl's report could not be read: {error}"))?;
    Ok(oer_lab_model::hubs::parse(&text)?)
}

#[cfg(test)]
mod tests;
