//! The service's drivers of the real stand: its boards through
//! `oer-lab-board`, the router over its SSH and the phone over ADB.
//!
//! Each board has one owner here ([`BoardOwner`]): its operations take
//! turns on it in the order they asked. A board's radio works only on its
//! image's command, so a board has no end state to prove: after a lease
//! one that resets over its USB Serial/JTAG (`usb-jtag-rts`, wherever its
//! ladder lists it) is reset into its image over RTS, which stops whatever
//! the lease left running, and is ready again whatever the reset did.

use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use oer_lab_arbiter::{
    journal::Journal,
    readiness::{Confirmation, Recovery},
};
use oer_lab_board::stand::{Board, BoardConsole, ProfiledBoard};
use oer_lab_client::protocol::{LONGEST_OFF, Operation};
use oer_lab_model::{ResetStep, Stand, hubs::PortNumber, rom::ResetPath};
use oer_lab_records::{
    claims::{AIR, Claim, covers},
    journal::ImageIdentity,
    laptop::LaptopOperation,
    phone::PhoneOperation,
    readiness::{Emission, LAPTOP, OBSERVER, PHONE, ROUTER, resources},
};

use crate::service::{Drivers, OperationIo};

/// How long a board's port may take to return after a reset.
const REATTACH: Duration = Duration::from_secs(10);
/// How often a running operation looks at its stop flag.
const POLL: Duration = Duration::from_millis(50);

/// The stand's drivers; the programs they run (`uhubctl`, OpenOCD, `ssh`)
/// start under `parent`.
pub struct StandDrivers {
    parent: oer_host_os_process::Parent,
    /// The file system the stand file, the receipts and the inventory's
    /// sysfs are read in and the device cache is written in. A board's
    /// recorded chip is read, and its ports enumerated, on the host
    /// (`oer_board_device::devices`).
    fs: Arc<dyn oer_host_os_files::FileSystem>,
    /// The repository the service was built from: the chip profiles.
    root: PathBuf,
    stand_file: PathBuf,
    journal: Journal,
    /// What of ours lies on the phone.
    phone: oer_lab_phone::owed::Ledger,
    /// Each board's owner, by MAC.
    boards: Mutex<BTreeMap<String, Arc<BoardOwner>>>,
}

/// The one owner of a board in the service: its operations take turns in
/// the order they asked, so two operations of one lease (a flash and a
/// power cycle) never drive it at once.
#[derive(Default)]
pub(crate) struct BoardOwner {
    queue: Mutex<(u64, VecDeque<u64>)>,
    changed: Condvar,
}

/// One operation's turn on a board, until dropped.
pub(crate) struct Turn {
    owner: Arc<BoardOwner>,
    ticket: u64,
}

impl BoardOwner {
    /// Wait for this operation's turn, after every operation that asked
    /// before; refused once `stop` is set while waiting.
    pub(crate) fn take(self: &Arc<Self>, stop: &AtomicBool) -> Result<Turn> {
        let mut queue = lock(&self.queue);
        let ticket = queue.0;
        queue.0 += 1;
        queue.1.push_back(ticket);
        loop {
            if queue.1.front() == Some(&ticket) {
                return Ok(Turn {
                    owner: self.clone(),
                    ticket,
                });
            }
            if stop.load(Ordering::SeqCst) {
                queue.1.retain(|waiting| *waiting != ticket);
                self.changed.notify_all();
                return Err("stopped while waiting for the board".to_owned());
            }
            queue = self
                .changed
                .wait_timeout(queue, POLL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut queue = lock(&self.owner.queue);
        let ticket = self.ticket;
        queue.1.retain(|waiting| *waiting != ticket);
        self.owner.changed.notify_all();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

type Result<T> = std::result::Result<T, String>;

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

impl StandDrivers {
    pub fn new(
        parent: oer_host_os_process::Parent,
        fs: Arc<dyn oer_host_os_files::FileSystem>,
        root: PathBuf,
        stand_file: PathBuf,
        journal: Journal,
        phone: PathBuf,
    ) -> Self {
        Self {
            phone: oer_lab_phone::owed::Ledger::at(Arc::clone(&fs), phone),
            parent,
            fs,
            root,
            stand_file,
            journal,
            boards: Mutex::new(BTreeMap::new()),
        }
    }

    /// The user's receipts, in the drivers' file system.
    fn store(&self) -> Result<oer_board_device::image::Store> {
        oer_board_device::image::Store::open(Arc::clone(&self.fs)).map_err(text)
    }

    fn stand(&self) -> Result<Stand> {
        Stand::load(self.fs.as_ref(), &self.stand_file).map_err(text)
    }

    /// The owner of the board with `mac`.
    fn owner(&self, mac: &str) -> Arc<BoardOwner> {
        lock(&self.boards)
            .entry(mac.to_owned())
            .or_default()
            .clone()
    }

    /// The board `query` names, which `claims` must hold, and its MAC as the
    /// stand file writes it; without its turn: for what reads only the stand
    /// file.
    fn described(&self, query: &str, claims: &[Claim]) -> Result<(Board, String)> {
        let stand = self.stand()?;
        let entry = stand.resolve(query).map_err(text)?;
        if !covers(claims, &[Claim::board(&entry.mac)]) {
            return Err(format!(
                "the lease does not hold board `{}`; claim it",
                entry.id
            ));
        }
        // A board that is re-enumerating returns within this wait; one that
        // does not is an error, never a stand-in path a reset would open.
        let port =
            oer_board_device::discovery::wait_for(&entry.device_id().map_err(text)?, REATTACH)
                .map_err(text)?
                .ok_or_else(|| format!("board `{}` is not attached", entry.id))?;
        Ok((
            Board::new(self.parent, Arc::clone(&self.fs), &stand, entry, port).map_err(text)?,
            entry.mac.clone(),
        ))
    }

    /// `board` with its chip's profile, which every chip-dependent operation
    /// needs; refused for a chip without one.
    fn profiled(&self, board: Board) -> Result<ProfiledBoard> {
        board.profiled(&self.root).map_err(text)
    }

    /// The board `query` names, which `claims` must hold, on this
    /// operation's turn (refused when `stop` is set first).
    fn board(&self, query: &str, claims: &[Claim], stop: &AtomicBool) -> Result<(Board, Turn)> {
        let (_, mac) = self.described(query, claims)?;
        let turn = self.owner(&mac).take(stop)?;
        // The board's port may have moved while this operation waited.
        let (board, _) = self.described(query, claims)?;
        Ok((board, turn))
    }

    /// After a lease: reset `mac`'s board into its image over RTS when its
    /// ladder lists `usb-jtag-rts`, wherever it stands in the ladder, on its
    /// turn. Nothing is proven: it is ready whatever the reset did, and a
    /// failure, a stand file that could not be read included, is only
    /// reported.
    fn settle(&self, mac: &str) -> Confirmation {
        let reset = self
            .stand()
            .and_then(|stand| settling(&stand, mac))
            .and_then(|path| {
                let Some(path) = path else {
                    return Ok(());
                };
                self.owner(mac)
                    .take(&AtomicBool::new(false))
                    .and_then(|_turn| {
                        let (board, _) = self.described(mac, &[Claim::board(mac)])?;
                        self.profiled(board)?.reset(path).map(drop).map_err(text)
                    })
            });
        if let Err(error) = reset {
            eprintln!("lab-service: board {mac} was not reset after its lease: {error}");
        }
        Confirmation::Ready
    }

    /// The chip of every attached board, its ROM asked when no earlier
    /// answer is known, on each board's turn.
    fn detect(&self, stop: &AtomicBool) -> Result<serde_json::Value> {
        let chips = oer_build_chip_profile::Profile::all(&oer_host_os_files::Host, &self.root)
            .map_err(text)?;
        let mut found = Vec::new();
        for device in oer_board_device::devices().map_err(text)? {
            let mac = device.mac.to_string();
            let _turn = self.owner(&mac).take(stop)?;
            let chip = match device.chip.clone() {
                Some(chip) => chip,
                None => {
                    let name = oer_board_device::flash::detect(&device.port).map_err(text)?;
                    let profile = chips
                        .iter()
                        .find(|profile| profile.facts.espflash_chip == name)
                        .ok_or_else(|| {
                            format!("board {mac} is an {name}, which no chip profile names")
                        })?;
                    oer_board_device::device::remember_chip(
                        self.fs.as_ref(),
                        &device.mac,
                        &profile.facts.id,
                    )
                    .map_err(text)?;
                    profile.facts.id.clone()
                }
            };
            found.push(serde_json::json!({ "mac": mac, "chip": chip }));
        }
        Ok(serde_json::Value::Array(found))
    }

    fn flash(
        &self,
        board: &ProfiledBoard,
        bundle: &str,
        image: &ImageIdentity,
        owner: &str,
        skip_carried: bool,
    ) -> Result<serde_json::Value> {
        let bundle =
            oer_build_image_bundle::ImageBundle::load(&oer_host_os_files::Host, Path::new(bundle))
                .map_err(text)?;
        let store = self.store()?;
        if skip_carried && let Some(receipt) = board.carries(&store, &bundle).map_err(text)? {
            return Ok(serde_json::json!({ "written": false, "receipt": receipt }));
        }
        let receipt = board
            .flash(&store, &bundle, &image.name, &image.origin)
            .map_err(text)?;
        self.journal_flash(board, owner, image, &receipt)?;
        Ok(serde_json::json!({ "written": true, "receipt": receipt }))
    }

    /// Journal `receipt` as `image` written into `board` by `owner`.
    fn journal_flash(
        &self,
        board: &ProfiledBoard,
        owner: &str,
        image: &ImageIdentity,
        receipt: &oer_board_device::image::Receipt,
    ) -> Result<()> {
        let application = receipt
            .segment("application")
            .ok_or("the receipt names no application segment")?;
        self.journal
            .record_flash(
                owner.to_owned(),
                board.mac(),
                &ImageIdentity {
                    sha256: application.sha256.clone(),
                    ..image.clone()
                },
            )
            .map(|appended| crate::service::report_appended(self.journal.path(), appended))
            .map_err(text)
    }

    /// Stream `console` both ways until `io.stop`.
    fn console(&self, console: BoardConsole, io: &OperationIo) -> Result<()> {
        let output = &io.output;
        oer_board_device::console::duplex(
            console.into_port(),
            |wait| io.input.recv_timeout(wait),
            |bytes| output.write(bytes),
            &io.stop,
        )
        .map_err(|error| format!("the console failed: {error}"))
    }

    fn hub_port(&self, hub: &str, port: PortNumber, off: Duration, claims: &[Claim]) -> Result<()> {
        if off.is_zero() || off > LONGEST_OFF {
            return Err(format!(
                "a port stays off for a second at least and {} s at most, not {} s",
                LONGEST_OFF.as_secs(),
                off.as_secs()
            ));
        }
        let stand = self.stand()?;
        let found = stand
            .hub(hub)
            .ok_or_else(|| format!("the stand file has no hub `{hub}`"))?;
        let location = found.usb2.clone();
        if !covers(claims, &[Claim::hub_port(&location, port)]) {
            return Err(format!(
                "switching port {port} of hub `{hub}` needs a lease that holds it"
            ));
        }
        oer_lab_board::power::HubPower::new(oer_lab_board::power::HubPort { location, port })
            .cycle_holding(self.parent, off)
            .map_err(text)
    }
}

/// How `mac`'s board of `stand` is reset after a lease: over RTS when its
/// ladder lists `usb-jtag-rts`, else not at all.
fn settling(stand: &Stand, mac: &str) -> Result<Option<ResetPath>> {
    let entry = stand.resolve(mac).map_err(text)?;
    Ok(entry
        .reset
        .contains(&ResetStep::UsbJtagRts)
        .then_some(ResetPath::Rts))
}

/// What `board`'s flash holds, as its receipt says; the journal is history.
fn carried(store: &oer_board_device::image::Store, board: &Board) -> Result<String> {
    use oer_board_device::image::State;
    Ok(match store.state(board.mac()).map_err(text)? {
        Some(State::Started { receipt }) => format!(
            "{} (bundle {}), written by {}",
            receipt.image,
            receipt.digest.get(..12).unwrap_or(&receipt.digest),
            receipt.by
        ),
        Some(State::Written { receipt }) => format!(
            "{} written by {}, its start unconfirmed",
            receipt.image, receipt.by
        ),
        Some(State::Writing { by, .. }) => format!("unknown, a write by {by} did not finish"),
        None => "unknown".to_owned(),
    })
}

impl Drivers for StandDrivers {
    fn recover(&self, recovery: &Recovery) -> Confirmation {
        if let Some(mac) = recovery.resource.strip_prefix("board:") {
            return self.settle(mac);
        }
        if recovery.resource == ROUTER {
            // Its end state: its AP section disabled and no access point
            // running, its configuration kept, and its airtime limits at
            // mac80211's defaults.
            return match self
                .stand()
                .and_then(|stand| crate::router::park(self.parent, &stand, &self.journal))
            {
                Ok(()) => Confirmation::Ready,
                Err(error) => Confirmation::Unavailable {
                    reason: format!("the router's end state is not confirmed: {error}"),
                    emission: Emission::Unknown,
                },
            };
        }
        if recovery.resource == LAPTOP {
            // Its end state: the host's interface as it was, managed, and the radio switched off.
            let settled = self
                .stand()
                .and_then(|stand| crate::laptop::settle(self.parent, &stand));
            return match settled {
                Ok(()) => Confirmation::Ready,
                Err(reason) => Confirmation::Unavailable {
                    reason: format!("the laptop's radio is not given back: {reason}"),
                    // An access point of ours may still be on it.
                    emission: Emission::Unknown,
                },
            };
        }
        if recovery.resource == OBSERVER {
            // Its end state: nothing of ours on it. One that does not answer closes the air to nobody: what it served
            // it ends by itself a minute after the last word of ours (`oer_lab_router::second::SILENCE`).
            let settled = self
                .stand()
                .and_then(|stand| crate::observer::settle(self.parent, &stand));
            return match settled {
                Ok(()) => Confirmation::Ready,
                Err(reason) => Confirmation::Unavailable {
                    reason: format!("the air observer does not answer: {reason}"),
                    emission: Emission::Quiet,
                },
            };
        }
        if recovery.resource == PHONE {
            // Its end state: nothing of ours on it. Whatever it sends then is
            // its owner's, as any phone's near the stand.
            let settled = self
                .stand()
                .and_then(|stand| crate::phone::settle(self.parent, &stand, &self.phone));
            return match settled {
                Ok(()) => Confirmation::Ready,
                Err(reason) => Confirmation::Unavailable {
                    reason,
                    emission: Emission::Quiet,
                },
            };
        }
        Confirmation::Unavailable {
            reason: format!("no driver recovers `{}`", recovery.resource),
            emission: Emission::Unknown,
        }
    }

    fn inventory(&self) -> Result<Vec<oer_lab_client::protocol::AttachedBoard>> {
        let stand = self.stand().ok();
        // A sysfs that could not be read refuses the inventory: no board is
        // listed as absent on it.
        let devices = Path::new(oer_board_device::boards::SYSFS_USB_DEVICES);
        let boards =
            oer_board_device::boards::attached_in(self.fs.as_ref(), devices).map_err(text)?;
        // Read once: a report that could not be read or parsed is every
        // board's cause.
        let report = oer_lab_board::power::hubs(self.parent).map_err(text);
        Ok(inventory(
            self.fs.as_ref(),
            stand.as_ref(),
            report.as_deref().map_err(String::as_str),
            devices,
            &boards,
        ))
    }

    fn hubs(&self) -> std::result::Result<String, String> {
        oer_lab_board::power::report_text(self.parent).map_err(text)
    }

    fn resources(&self) -> std::result::Result<Vec<String>, String> {
        // No stand file: `cargo stand init` has not written it, and the stand
        // has no resource. One that cannot be looked at refuses.
        match self.fs.kind(&self.stand_file) {
            Ok(None) => Ok(Vec::new()),
            Ok(Some(_)) => Ok(resources(&self.stand()?)),
            Err(error) => Err(format!("{}: {error}", self.stand_file.display())),
        }
    }

    /// The phone and the laptop's radio have something to prepare, for a lease that names them: a
    /// lease of the whole stand is granted whether they can be had or not.
    fn prepare(&self, resource: &str, claims: &[Claim]) -> std::result::Result<(), String> {
        if resource == PHONE && claims.iter().any(|claim| claim.resource == PHONE) {
            crate::phone::is_ready(self.parent, &self.stand()?, &self.phone)?;
        }
        if resource == LAPTOP && claims.iter().any(|claim| claim.resource == LAPTOP) {
            crate::laptop::hold(self.parent, &self.stand()?)?;
        }
        Ok(())
    }

    fn attached(&self) -> Result<Vec<(String, String)>> {
        Ok(oer_board_device::discovery::attached()
            .map_err(text)?
            .into_iter()
            .filter_map(|port| Some((port.port, port.mac?.to_string())))
            .collect())
    }

    fn run(
        &self,
        operation: &Operation,
        claims: &[Claim],
        io: OperationIo,
    ) -> std::result::Result<serde_json::Value, String> {
        if let Some(refusal) = air_refusal(operation, claims) {
            return Err(refusal);
        }
        let stop = io.stop.clone();
        match operation {
            Operation::Flash {
                board,
                bundle,
                image,
                owner,
                skip_carried,
            } => {
                let (board, _turn) = self.board(board, claims, &stop)?;
                let board = self.profiled(board)?;
                self.flash(&board, bundle, image, owner, *skip_carried)
            }
            Operation::FlashConsole {
                board,
                bundle,
                image,
                owner,
            } => {
                let (board, _turn) = self.board(board, claims, &stop)?;
                let board = self.profiled(board)?;
                let bundle = oer_build_image_bundle::ImageBundle::load(
                    &oer_host_os_files::Host,
                    Path::new(bundle),
                )
                .map_err(text)?;
                let store = self.store()?;
                into_console(&mut BoardIntoConsole {
                    stand: self,
                    board: &board,
                    store: &store,
                    bundle: &bundle,
                    image,
                    owner,
                    io: &io,
                    started: None,
                })
            }
            Operation::Reset { board, path } => {
                let (board, _turn) = self.board(board, claims, &stop)?;
                // A hub port's power cycle needs no chip profile.
                Ok(serde_json::json!(
                    match path {
                        Some(ResetPath::Power) => board.power_reset(),
                        Some(path) => self.profiled(board)?.reset(*path),
                        None => self.profiled(board)?.restart(),
                    }
                    .map_err(text)?
                ))
            }
            Operation::Examine { board } => {
                let (board, _turn) = self.board(board, claims, &stop)?;
                let examination = self.profiled(board)?.examine().map_err(text)?;
                Ok(examination.record())
            }
            Operation::Console { board, reset } => {
                let (board, _turn) = self.board(board, claims, &stop)?;
                // A start resets into the image, which needs the chip profile.
                let console = if *reset {
                    let console = self.profiled(board)?.open_console_from_reset();
                    // The reset's edge has passed: what the stream holds from
                    // here was read after it.
                    if console.is_ok() {
                        io.output.ready();
                    }
                    console
                } else {
                    board.open_console()
                }
                .map_err(text)?;
                self.console(console, &io)?;
                Ok(serde_json::Value::Null)
            }
            Operation::ReadConsole { board, watch_ms } => {
                let (board, _turn) = self.board(board, claims, &stop)?;
                Ok(serde_json::json!(
                    board
                        .console(Duration::from_millis(*watch_ms))
                        .map_err(text)?
                ))
            }
            Operation::PowerCycle { board } => {
                let (board, _turn) = self.board(board, claims, &stop)?;
                let returned = board.power_cycle_observed().map_err(text)?.verdict()?;
                Ok(serde_json::json!(returned.as_millis() as u64))
            }
            Operation::ProvePowerLoss { board } => {
                let (board, _turn) = self.board(board, claims, &stop)?;
                let returned = self
                    .profiled(board)?
                    .prove_power_loss()
                    .map_err(text)?
                    .verdict()?;
                Ok(serde_json::json!(returned.as_millis() as u64))
            }
            Operation::Router { request } => {
                if !covers(claims, &[Claim::shared(ROUTER)]) {
                    return Err("a router operation needs a lease that holds the router".to_owned());
                }
                if matches!(
                    request,
                    oer_lab_records::router::RouterOperation::SetAirtimeLimit { .. }
                ) && !covers(claims, &[Claim::exclusive(ROUTER)])
                {
                    return Err(
                        "setting the router's airtime limits needs a lease that holds the \
                         router exclusively"
                            .to_owned(),
                    );
                }
                if matches!(
                    request,
                    oer_lab_records::router::RouterOperation::MonitorCapture { .. }
                ) && !covers(claims, &[Claim::exclusive(ROUTER)])
                {
                    return Err(
                        "a monitor capture needs a lease that holds the router exclusively"
                            .to_owned(),
                    );
                }
                if matches!(
                    request,
                    oer_lab_records::router::RouterOperation::HoldRate { .. }
                        | oer_lab_records::router::RouterOperation::LimitPower { .. }
                        | oer_lab_records::router::RouterOperation::CountSharedPpdus
                ) && !covers(claims, &[Claim::exclusive(ROUTER)])
                {
                    return Err(
                        "holding what the router sends by, or counting it, needs a lease that holds \
                         the router exclusively"
                            .to_owned(),
                    );
                }
                crate::router::run(self.parent, request, &self.stand()?, &io, &self.journal)
            }
            Operation::Laptop { request } => {
                if !covers(claims, &[Claim::exclusive(LAPTOP)]) {
                    return Err(
                        "an operation of the laptop's radio needs a lease that holds it exclusively"
                            .to_owned(),
                    );
                }
                crate::laptop::run(self.parent, request, &self.stand()?, &io)
            }
            Operation::Observe {
                channel,
                width,
                octets,
            } => {
                if !covers(claims, &[Claim::exclusive(OBSERVER)]) {
                    return Err(
                        "to observe the air needs a lease that holds the observer exclusively"
                            .to_owned(),
                    );
                }
                let what = (*channel, *width, *octets);
                crate::observer::listen(self.parent, &self.stand()?, what, &io)
            }
            Operation::SecondRouter { request } => {
                if !covers(
                    claims,
                    &[Claim::exclusive(OBSERVER), Claim::exclusive(ROUTER)],
                ) {
                    return Err(
                        "the second router serves under a lease that holds it, the observer, and the \
                         router exclusively"
                            .to_owned(),
                    );
                }
                crate::second::run(self.parent, request, &self.stand()?, &io)
            }
            Operation::SecondState => {
                if !covers(claims, &[Claim::exclusive(OBSERVER)]) {
                    return Err(
                        "to ask the second router needs a lease that holds it, the observer, exclusively"
                            .to_owned(),
                    );
                }
                crate::second::state(self.parent, &self.stand()?)
            }
            Operation::Phone { request } => {
                if !covers(claims, &[Claim::exclusive(PHONE)]) {
                    return Err(
                        "a phone operation needs a lease that holds the phone exclusively"
                            .to_owned(),
                    );
                }
                crate::phone::run(self.parent, request, &self.stand()?, &self.phone, stop)
            }
            Operation::ProbeRouter => {
                if !covers(claims, &[Claim::shared(ROUTER)]) {
                    return Err("probing the router needs a lease that holds it".to_owned());
                }
                serde_json::to_value(oer_lab_router::fixtures::probe_remote(
                    self.parent,
                    &self.stand_file,
                ))
                .map_err(text)
            }
            Operation::Detect => {
                if !covers(claims, &[Claim::stand()]) {
                    return Err("detecting the attached boards needs the whole stand".to_owned());
                }
                self.detect(&stop)
            }
            Operation::Describe { board } => {
                let (board, _) = self.described(board, claims)?;
                let port = oer_board_device::discovery::port_of(board.mac())
                    .map_err(text)?
                    .map_or_else(|| "no port".to_owned(), |port| port.display().to_string());
                let image = carried(&self.store()?, &board)?;
                // Why the chip-dependent operations are refused, if they are.
                let without_profile = self.profiled(board).err();
                Ok(serde_json::json!({
                    "port": port,
                    "image": image,
                    "without_profile": without_profile,
                }))
            }
            Operation::HubPort {
                hub,
                port,
                off_secs,
            } => {
                self.hub_port(hub, *port, Duration::from_secs(*off_secs), claims)?;
                Ok(serde_json::Value::Null)
            }
        }
    }
}

/// The stages of a write into a console, in their order: the held write,
/// the console opened without a reset, the start by the console's own
/// reset (its readiness sent at once), the start's confirmation, the
/// journal, then the console's stream until the operation stops.
trait IntoConsole {
    type Written;
    type Console;
    fn write(&mut self) -> Result<Self::Written>;
    /// The written receipt, as the answer names it.
    fn receipt(&self, written: &Self::Written) -> serde_json::Value;
    /// Open the console; no reset line is touched.
    fn open(&mut self) -> Result<Self::Console>;
    /// The start's reset; a failure may come after its edge.
    fn start(&mut self, console: &mut Self::Console) -> Result<()>;
    fn confirm(&mut self, written: Self::Written) -> Result<()>;
    fn journal(&mut self) -> Result<()>;
    fn stream(&mut self, console: Self::Console) -> Result<()>;
}

/// Run `steps` in their order. A failure before the write leaves nothing
/// written; from the write on, every failure names the stage it stopped at,
/// what was already reached, and the written receipt.
fn into_console<S: IntoConsole>(steps: &mut S) -> Result<serde_json::Value> {
    let written = steps
        .write()
        .map_err(|error| format!("the write failed: {error}"))?;
    let receipt = steps.receipt(&written);
    let stopped = |stage: &str, reached: &str, error: String| {
        format!("the {stage} failed: {error}; {reached}; receipt {receipt}")
    };
    let mut console = steps
        .open()
        .map_err(|error| stopped("console's opening", "written, not started", error))?;
    steps.start(&mut console).map_err(|error| {
        stopped(
            "start's reset",
            "written; the reset may have started the image, its start unconfirmed",
            error,
        )
    })?;
    steps.confirm(written).map_err(|error| {
        stopped(
            "start's confirmation",
            "written and reset into the image, its start unconfirmed",
            error,
        )
    })?;
    steps
        .journal()
        .map_err(|error| stopped("journal", "written and started, not journaled", error))?;
    steps
        .stream(console)
        .map_err(|error| stopped("console", "written, started and journaled", error))?;
    Ok(serde_json::json!({ "written": true, "receipt": receipt }))
}

/// [`IntoConsole`] on a board of the stand.
struct BoardIntoConsole<'a> {
    stand: &'a StandDrivers,
    board: &'a ProfiledBoard,
    store: &'a oer_board_device::image::Store,
    bundle: &'a oer_build_image_bundle::ImageBundle,
    image: &'a ImageIdentity,
    owner: &'a str,
    io: &'a OperationIo,
    started: Option<oer_board_device::image::Receipt>,
}

impl<'a> IntoConsole for BoardIntoConsole<'a> {
    type Written = oer_board_device::image::Written<'a>;
    type Console = BoardConsole;

    fn write(&mut self) -> Result<Self::Written> {
        self.board
            .write_held(
                self.store,
                self.bundle,
                &self.image.name,
                &self.image.origin,
            )
            .map_err(text)
    }

    fn receipt(&self, written: &Self::Written) -> serde_json::Value {
        serde_json::to_value(written.receipt())
            .unwrap_or_else(|error| serde_json::json!({ "unrecorded": error.to_string() }))
    }

    fn open(&mut self) -> Result<BoardConsole> {
        self.board.open_console().map_err(text)
    }

    fn start(&mut self, console: &mut BoardConsole) -> Result<()> {
        console.reset_into_image().map_err(text)?;
        // The reset's edge has passed: what the stream holds from here was
        // read after it.
        self.io.output.ready();
        Ok(())
    }

    fn confirm(&mut self, written: Self::Written) -> Result<()> {
        self.started = Some(written.started().map_err(text)?);
        Ok(())
    }

    fn journal(&mut self) -> Result<()> {
        let receipt = self
            .started
            .as_ref()
            .ok_or("no confirmed start to journal")?;
        self.stand
            .journal_flash(self.board, self.owner, self.image, receipt)
    }

    fn stream(&mut self, console: BoardConsole) -> Result<()> {
        self.stand.console(console, self.io)
    }
}

/// Why a lease holding `claims` may not run `operation`. A board's radio
/// works only on its image's command, which the scenario that gives it
/// claims the air for; a router operation turns the router's own radio on,
/// so its lease must hold the air. A monitor capture alone sends nothing: its
/// access point is down, and its one interface is a monitor with IPv6 off
/// (`oer-lab-capture`, `monitor`), so it may stand beside who holds the air.
fn air_refusal(operation: &Operation, claims: &[Claim]) -> Option<String> {
    let request = match operation {
        Operation::Router { request } => request,
        Operation::Laptop {
            request:
                LaptopOperation::Serve { .. }
                | LaptopOperation::Join { .. }
                | LaptopOperation::Try { .. }
                | LaptopOperation::Ping { .. },
        } if !covers(claims, &[Claim::shared(AIR)]) => {
            return Some("the laptop's radio sends for us: the lease must hold the air".to_owned());
        }
        Operation::SecondRouter { .. } if !covers(claims, &[Claim::shared(AIR)]) => {
            return Some("the second router sends for us: the lease must hold the air".to_owned());
        }
        Operation::Phone {
            request:
                PhoneOperation::Join { .. } | PhoneOperation::Ping { .. } | PhoneOperation::Find { .. },
        } if !covers(claims, &[Claim::shared(AIR)]) => {
            return Some("the phone sends for us: the lease must hold the air".to_owned());
        }
        _ => return None,
    };
    let silent = matches!(
        request,
        oer_lab_records::router::RouterOperation::MonitorCapture { .. }
    );
    (!silent && !covers(claims, &[Claim::shared(AIR)]))
        .then(|| "a router operation radiates: the lease must hold the air".to_owned())
}

/// The attached `boards` as the inventory names them: each one's stand-file
/// id in `stand`, its hub port and whether the stand may power-cycle it, by
/// `uhubctl`'s `report` (or why it could not be read or parsed, which every
/// board's `power` then names) and the sysfs USB device directory
/// `devices`.
fn inventory(
    fs: &dyn oer_host_os_files::FileSystem,
    stand: Option<&Stand>,
    report: std::result::Result<&[oer_lab_model::hubs::HubStatus], &str>,
    devices: &Path,
    boards: &[oer_board_device::boards::Attached],
) -> Vec<oer_lab_client::protocol::AttachedBoard> {
    boards
        .iter()
        .map(|attached| {
            let board = stand.and_then(|stand| stand.board_by_mac(&attached.mac));
            let hub_port = oer_lab_board::hub::parent(&attached.location)
                .map(|(hub, port)| format!("{hub}:{port}"));
            oer_lab_client::protocol::AttachedBoard {
                id: board.map(|board| board.id.clone()),
                mac: attached.mac.clone(),
                location: attached.location.clone(),
                tty: attached.tty.as_ref().map(|tty| tty.display().to_string()),
                power: report.map_err(str::to_owned).and_then(|report| {
                    oer_lab_board::hub::power_port(fs, devices, report, stand, &attached.location)
                        .map(drop)
                        .map_err(|why| why.to_string())
                }),
                warning: board
                    .and_then(|board| board.ignored_port(hub_port.as_deref().unwrap_or("-"))),
                hub_port,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
