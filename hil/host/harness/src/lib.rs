//! The life cycle every HIL scenario program runs through.
//!
//! A scenario is an ordinary host program: it names the image its device
//! under test runs and the services that image must serve, and lists its
//! cases. [`main`] builds the image through the image pipeline before it
//! waits for the stand, leases the board, flashes the image unless the
//! board's receipt says it already runs it, opens the board's console with
//! a reset, checks that the running image is the built one (its Hello's
//! identity) and serves every required service,
//! runs the cases and releases the stand: the link first, then the board,
//! then the lease, also on an error or a cancellation.
//!
//! The harness knows no scenario, service or equipment. The files it writes are the
//! run's (`target/hil/runs/`): the octets of each operation that a case runs beside its
//! devices ([`Cx::operate`]), as they come, and the results, after the lease is released.
//! A case talks to the device through [`Cx`] and decides its own verdict;
//! the harness prints each case's outcome as it is known, the device's
//! diagnostic lines and, after the cases, the link's counters that tell of
//! a loss, finishes the device under the lease, and exits with
//! the scenario's verdict: 0 when every case passed, 1 when one failed, 3 when none
//! did and the scenario itself is wrong, and 2 when one was not judged (the stand, the
//! link, what it judges by, its time or a cancellation) or never began, or when the finish
//! was not clean.
#![expect(let_underscore_drop, reason = "the sites are the host line's debt")]
#![expect(
    clippy::let_underscore_must_use,
    reason = "the sites are the host line's debt"
)]
#![forbid(unsafe_code)]

use std::{num::NonZeroU16, process::ExitCode, sync::Arc, time::Duration};

/// What [`DeviceCx::post`] gives and [`DeviceCx::wait`] takes.
pub use oer_board_host_link::Posted;
pub use oer_board_host_link::Stream;
use oer_board_host_link::{Boot, CallError, Link};
pub use oer_board_host_link::{LineShown, SaidLine, SaidValue};
use oer_protocols_host_link_wire::{Endpoint, Key, Opens, Whole};
use serde::Deserialize;

mod build;
mod clocks;
mod dut;
mod examine;
#[cfg(test)]
mod fakes;
mod finish;
mod guest;
mod keys;
mod operate;
mod profile;
mod run;
mod source;
mod stacks;
mod stand;
mod unserved;

pub use build::{Build, Group, Need};
pub use examine::CrashChain;
pub use finish::Cleanup;
pub use guest::Guest;
pub use oer_analysis_profile::{Owned, Permille, Table, names};
pub use oer_build_image_bundle::BuildChoice;
pub use oer_lab_access::laboratory::Operation;
pub use oer_lab_access::peer_line::Report;
pub use operate::{Operated, Operating};
pub use profile::Profiled;
pub use run::{Cause, Ended, Outcome, Verdict};

/// What a scenario's `main` returns: this process as the scenario's tool,
/// or as the stub of one of its children.
pub type Main = oer_host_os_process::stub::Role<ExitCode>;

/// One device under test of a scenario: its role, the image it runs
/// (`oer_build_image_build::images`) and the services that image must serve
/// (each its `Service::KEYS`).
#[derive(Clone, Copy, Debug)]
pub struct Role {
    pub(crate) name: &'static str,
    pub(crate) image: &'static str,
    pub(crate) services: &'static [&'static [Key]],
}

impl Role {
    pub const fn new(
        name: &'static str,
        image: &'static str,
        services: &'static [&'static [Key]],
    ) -> Self {
        Self {
            name,
            image,
            services,
        }
    }

    pub const fn name(&self) -> &'static str {
        self.name
    }
}

/// A scenario's devices under test: one, or several by role.
#[derive(Clone, Copy, Debug)]
enum Devices {
    One(Role),
    Roles(&'static [Role]),
}

/// What a scenario needs from the stand and the devices.
#[derive(Clone, Copy, Debug)]
pub struct Scenario {
    pub(crate) name: &'static str,
    devices: Devices,
    /// How its cases use the air: none (an image's radio works only on its
    /// command, so a scenario that never commands one leases the board
    /// alone), shared when they turn a radio on, exclusive when they
    /// measure it.
    pub(crate) air: Option<oer_lab_access::laboratory::Mode>,
    /// The period of its profile, where its cases judge it:
    /// it has one whether the run asks for it or not.
    profile: Option<Duration>,
    /// The image of the ESP-IDF catalog that a case may have on the board for a while.
    pub(crate) guest: Option<&'static str>,
}

impl Scenario {
    /// A scenario named `name` whose one device under test (the role
    /// `dut`) runs `image` (`oer_build_image_build::images`), which must
    /// serve every service of `services` (each its `Service::KEYS`).
    pub const fn new(
        name: &'static str,
        image: &'static str,
        services: &'static [&'static [Key]],
    ) -> Self {
        Self {
            name,
            devices: Devices::One(Role::new("dut", image, services)),
            air: None,
            profile: None,
            guest: None,
        }
    }

    /// A scenario named `name` over several devices under test, each named
    /// by its role.
    pub const fn with_roles(name: &'static str, roles: &'static [Role]) -> Self {
        Self {
            name,
            devices: Devices::Roles(roles),
            air: None,
            profile: None,
            guest: None,
        }
    }

    /// The scenario, each of whose cases is profiled by a tick every
    /// `period`, for cases that judge it ([`Cx::profile`]).
    pub const fn profiled(self, period: Duration) -> Self {
        Self {
            profile: Some(period),
            ..self
        }
    }

    /// The scenario, whose cases may have `image` of the ESP-IDF catalog on the board of a device for a while
    /// ([`Cx::guest`]). It is built with the scenario's own images, before a board is held.
    pub const fn visited_by(self, image: &'static str) -> Self {
        Self {
            guest: Some(image),
            ..self
        }
    }

    /// Its devices under test, the first the one [`Cx`]'s own requests go to.
    pub(crate) fn roles(&self) -> &[Role] {
        match &self.devices {
            Devices::One(role) => core::slice::from_ref(role),
            Devices::Roles(roles) => roles,
        }
    }

    /// This scenario, whose cases turn a radio on.
    pub const fn using_air(self) -> Self {
        Self {
            air: Some(oer_lab_access::laboratory::Mode::Shared),
            ..self
        }
    }

    /// This scenario, whose cases measure the radio: no other radio work
    /// runs beside it.
    pub const fn using_air_exclusively(self) -> Self {
        Self {
            air: Some(oer_lab_access::laboratory::Mode::Exclusive),
            ..self
        }
    }

    pub const fn name(&self) -> &'static str {
        self.name
    }
}

/// One case of a scenario: its name, how long it may take and what it runs.
#[derive(Clone, Copy)]
pub struct Case {
    pub name: &'static str,
    /// Each of its waits on a device or an operation ends with it, and past it the case is not judged, unless it
    /// failed.
    pub within: Duration,
    pub run: fn(&mut Cx<'_>) -> Result<(), Failure>,
}

/// Why a case did not pass.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Failure {
    /// The device's behavior refutes the case.
    Fail(String),
    /// The case says nothing of the device, for this cause.
    NotJudged(Cause, String),
    /// The scenario is wrong: it asks for what it does not declare, or for what cannot be.
    Defect(String),
}

/// The time of a case, which its waits share.
#[derive(Clone)]
pub(crate) struct CaseTime {
    clock: Arc<dyn oer_host_os_clock::WaitClock>,
    ends: oer_portable_time_values::Instant,
}

impl CaseTime {
    /// From now for `within`.
    pub(crate) fn of(within: Duration, clock: &Arc<dyn oer_host_os_clock::WaitClock>) -> Self {
        Self {
            ends: clock.now().saturating_add(oer_host_os_clock::span(within)),
            clock: Arc::clone(clock),
        }
    }

    /// `limit`, or what is left where that is less.
    pub(crate) fn left(&self, limit: Duration) -> Duration {
        let left = self.ends.saturating_duration_since(self.clock.now());
        limit.min(Duration::from_micros(left.as_micros()))
    }

    /// The moment `limit` from now, or the case's end where that comes first, for something new that is asked.
    ///
    /// # Errors
    /// The case's time is over.
    pub(crate) fn until(
        &self,
        limit: Duration,
    ) -> Result<oer_portable_time_values::Instant, Failure> {
        let left = self.allows(limit)?;
        Ok(self
            .clock
            .now()
            .saturating_add(oer_host_os_clock::span(left)))
    }

    /// What is left until `ends`.
    pub(crate) fn rest(&self, ends: oer_portable_time_values::Instant) -> Duration {
        Duration::from_micros(ends.saturating_duration_since(self.clock.now()).as_micros())
    }

    /// `limit`, or what is left where that is less, for something new that is asked of a device.
    ///
    /// # Errors
    /// Nothing is left.
    fn allows(&self, limit: Duration) -> Result<Duration, Failure> {
        let left = self.left(limit);
        if left.is_zero() && !limit.is_zero() {
            let why = "nothing more is asked of a device".to_owned();
            return Err(Failure::NotJudged(Cause::Time, why));
        }
        Ok(left)
    }
}

/// `Ok` when `condition` holds, otherwise a failure naming `what`.
pub fn check(condition: bool, what: impl Into<String>) -> Result<(), Failure> {
    if condition {
        Ok(())
    } else {
        Err(Failure::Fail(what.into()))
    }
}

/// A case's access to the devices under test and the stand's equipment.
/// Its own requests, resets and counters go to a scenario's one device; in a
/// scenario of several roles they are the scenario's mistake, and
/// [`Cx::device`] reaches each device by its role.
pub struct Cx<'a> {
    first: DeviceCx<'a>,
    others: Vec<DeviceCx<'a>>,
    /// What the case measured, in the order it measured it.
    measurements: Vec<(String, serde_json::Value)>,
    case: &'static str,
    equipment: &'a dyn operate::Equipment,
    time: CaseTime,
    /// The operations the case began, whose ends the runner awaits.
    left: Vec<operate::Left>,
}

/// A forwarded operation in a scenario of several devices: the case names
/// the device it reaches.
fn several(others: usize) -> Failure {
    Failure::Defect(format!(
        "the scenario has {} devices: the case names the one it reaches with Cx::device",
        others.saturating_add(1)
    ))
}

/// One device under test during a case: its link, running boot and resets.
pub struct DeviceCx<'a> {
    role: &'static str,
    dut: &'a mut (dyn dut::Device + 'a),
    boot: Boot,
    /// A request whose outcome is unknown: the device may still run it, so
    /// the boot takes no further request.
    unconfirmed: Option<u16>,
    time: CaseTime,
}

impl<'a> Cx<'a> {
    fn new(
        case: &'static str,
        first: DeviceCx<'a>,
        others: Vec<DeviceCx<'a>>,
        (equipment, time): (&'a dyn operate::Equipment, CaseTime),
    ) -> Self {
        Self {
            first,
            others,
            measurements: Vec::new(),
            case,
            equipment,
            time,
            left: Vec::new(),
        }
    }

    /// Run `operation` on the stand's equipment beside the case, which calls it `name`: the
    /// file of its octets, beside the run's results, ends with that name, and the results tell
    /// the file and the operation's result. The case's group leases what it needs
    /// ([`Group::leasing`]).
    ///
    /// It runs until its guard ends it or is dropped; its end is awaited before the next case.
    ///
    /// # Errors
    /// The file or the operation was not begun: the case is not judged.
    pub fn operate(&mut self, name: &str, operation: Operation) -> Result<Operating, Failure> {
        let (operating, left) = operate::start(
            self.equipment,
            (self.case, self.time.clone()),
            name,
            operation,
        )
        .map_err(|error| {
            let why = format!("the operation `{name}` was not begun: {error}");
            Failure::NotJudged(Cause::Stand, why)
        })?;
        self.left.push(left);
        Ok(operating)
    }

    /// The device under test of `role`; an unknown role is the
    /// scenario's own mistake.
    pub fn device(&mut self, role: &str) -> Result<&mut DeviceCx<'a>, Failure> {
        if self.first.role == role {
            return Ok(&mut self.first);
        }
        self.others
            .iter_mut()
            .find(|device| device.role == role)
            .ok_or_else(|| Failure::Defect(format!("the scenario has no device `{role}`")))
    }

    fn devices(self) -> impl Iterator<Item = DeviceCx<'a>> {
        core::iter::once(self.first).chain(self.others)
    }

    /// The scenario's one device, for the forwarded operations below; in a
    /// scenario of several roles they are its mistake: its case
    /// names each device it reaches ([`Cx::device`]).
    fn only(&self) -> Result<&DeviceCx<'a>, Failure> {
        if self.others.is_empty() {
            Ok(&self.first)
        } else {
            Err(several(self.others.len()))
        }
    }

    /// [`Cx::only`], mutably.
    fn only_mut(&mut self) -> Result<&mut DeviceCx<'a>, Failure> {
        if self.others.is_empty() {
            Ok(&mut self.first)
        } else {
            Err(several(self.others.len()))
        }
    }

    /// What the device's image was built with.
    pub fn built(&self) -> Result<&BuildChoice, Failure> {
        Ok(self.only()?.built())
    }

    /// The device's running boot.
    pub fn boot(&self) -> Result<&Boot, Failure> {
        Ok(self.only()?.boot())
    }

    /// [`DeviceCx::raises_unserved`] on the device.
    pub fn raises_unserved(&mut self, hart: usize, line: u8) -> Result<(), Failure> {
        self.only_mut()?.raises_unserved(hart, line);
        Ok(())
    }

    /// [`DeviceCx::call`] on the device.
    pub fn call<E: Whole>(
        &mut self,
        request: E,
        timeout: Duration,
    ) -> Result<E::Response<'static>, Failure> {
        self.only_mut()?.call(request, timeout)
    }

    /// [`DeviceCx::call_told`] on the device.
    pub fn call_told<E: Endpoint, T>(
        &mut self,
        request: E,
        timeout: Duration,
        told: impl FnOnce(E::Response<'_>) -> T,
    ) -> Result<T, Failure>
    where
        for<'p> E::Response<'p>: Deserialize<'p>,
    {
        self.only_mut()?.call_told(request, timeout, told)
    }

    /// [`DeviceCx::open`] on the device.
    pub fn open<E: Opens + Whole>(
        &mut self,
        request: E,
        window: NonZeroU16,
        timeout: Duration,
    ) -> Result<(E::Response<'static>, Stream<E>), Failure> {
        self.only_mut()?.open(request, window, timeout)
    }

    /// [`DeviceCx::next`] on the device.
    pub fn next<E: Opens, T>(
        &mut self,
        stream: &mut Stream<E>,
        within: Duration,
        told: impl FnOnce(E::Event<'_>) -> T,
    ) -> Result<Option<T>, Failure>
    where
        for<'p> E::Event<'p>: Deserialize<'p>,
    {
        self.only_mut()?.next(stream, within, told)
    }

    /// [`DeviceCx::profile`] on the device.
    pub fn profile(&mut self) -> Result<Profiled, Failure> {
        self.only_mut()?.profile()
    }

    /// [`DeviceCx::reset`] on the device.
    pub fn reset(&mut self) -> Result<&Boot, Failure> {
        self.only_mut()?.reset()
    }

    /// Have the scenario's guest ([`Scenario::visited_by`]) on the board of `role`'s device, once it speaks `protocol`. The
    /// device is another boot of its own image as the guest goes, by its end or by any way out of the case.
    ///
    /// # Errors
    /// The case is not judged: the guest was not written or said nothing. The board has its own image again.
    pub fn guest(&mut self, role: &str, protocol: u32) -> Result<Guest<'_, 'a>, Failure> {
        let device = self.device(role)?;
        let role = device.role;
        let wire = device.guest()?;
        Guest::ready(self, role, wire, protocol)
    }

    /// [`DeviceCx::power_cycle`] on the device.
    pub fn power_cycle(&mut self) -> Result<&Boot, Failure> {
        self.only_mut()?.power_cycle()
    }

    /// [`DeviceCx::leaves_its_boot`] on the device.
    pub fn leaves_its_boot(&mut self, limit: Duration) -> Result<Duration, Failure> {
        self.only_mut()?.leaves_its_boot(limit)
    }

    /// [`DeviceCx::crash_chain`] on the device.
    pub fn crash_chain(&mut self, timeout: Duration) -> Result<Option<CrashChain>, Failure> {
        self.only_mut()?.crash_chain(timeout)
    }

    /// [`DeviceCx::follow_restart`] on the device.
    pub fn follow_restart(&mut self) -> Result<&Boot, Failure> {
        self.only_mut()?.follow_restart()
    }

    /// [`DeviceCx::heard`] on the device.
    pub fn heard(&mut self) -> Result<&[LineShown], Failure> {
        Ok(self.only_mut()?.heard())
    }

    /// [`DeviceCx::console_returned`] on the device.
    pub fn console_returned(&mut self) -> Result<(), Failure> {
        self.only_mut()?.console_returned()
    }

    /// [`DeviceCx::follow_restart_unread`] on the device.
    pub fn follow_restart_unread(&mut self, unread: Duration) -> Result<&Boot, Failure> {
        self.only_mut()?.follow_restart_unread(unread)
    }

    /// Record a measurement `name` of the case: printed at once, and kept in
    /// the run's results file with the case's name.
    /// A measurement reports; it never decides the case.
    pub fn measure(&mut self, name: impl Into<String>, value: serde_json::Value) {
        let name = name.into();
        println!("  measure {name}: {value}");
        self.measurements.push((name, value));
    }
}

impl<'a> DeviceCx<'a> {
    fn new(
        role: &'static str,
        dut: &'a mut (dyn dut::Device + 'a),
        boot: Boot,
        time: CaseTime,
    ) -> Self {
        Self {
            role,
            dut,
            boot,
            unconfirmed: None,
            time,
        }
    }

    /// What the run's image was built with: its features in Cargo's words
    /// and the instrumentation they resulted in, from the bundle the
    /// harness built and checked against the running image.
    pub fn built(&self) -> &BuildChoice {
        self.dut.built()
    }

    fn link(&self) -> Result<&Link, Failure> {
        self.dut.link().ok_or_else(|| {
            let why = format!("the device under test `{}` has no link", self.role);
            Failure::NotJudged(Cause::Link, why)
        })
    }

    /// The running boot.
    pub fn boot(&self) -> &Boot {
        &self.boot
    }

    /// The case raises `line` of the hart of number `hart`, which its image has no handler for, on the
    /// running boot: it does not fail for that one.
    pub fn raises_unserved(&mut self, hart: usize, line: u8) {
        self.dut.expects_unserved(&self.boot, hart, line);
    }

    /// Send `request` and wait up to `timeout` for its response, as it came:
    /// for a case that checks a refusal itself. The case's own time does not shorten it, for the answer has no word
    /// for that; [`DeviceCx::call`] has.
    pub fn request<E: Whole>(
        &mut self,
        request: E,
        timeout: Duration,
    ) -> Result<E::Response<'static>, CallError> {
        if let Some(request_id) = self.unconfirmed {
            return Err(CallError::Unconfirmed { request_id });
        }
        let posted = self.linked()?.post(&self.boot, request)?;
        let result = self.linked()?.wait(&self.boot, posted, timeout);
        if let Err(CallError::Unconfirmed { request_id }) = result {
            self.unconfirmed = Some(request_id);
        }
        result
    }

    /// End the profile of the case so far, print it and give it, for a case
    /// that judges it; nothing of the case after it is profiled. Without one the case is
    /// not judged: the run's `--profile` or the scenario's own period
    /// ([`Scenario::profiled`]) asks for it.
    pub fn profile(&mut self) -> Result<Profiled, Failure> {
        self.dut
            .profile(&self.boot)
            .unwrap_or_else(|| Err("the case has no profile".to_owned()))
            .inspect(|profiled| println!("{profiled}"))
            .map_err(|why| Failure::NotJudged(Cause::Evidence, why))
    }

    /// Have the case's profile begin here, without what came before; nothing in a run that asks for none.
    pub fn profile_from_here(&mut self) {
        self.dut.profile_from_here(&self.boot);
    }

    /// End the profile, as [`Self::profile`], in a run that asks for one.
    pub fn profile_if_asked(&mut self) -> Result<Option<Profiled>, Failure> {
        self.dut
            .profile(&self.boot)
            .transpose()
            .map_err(|why| Failure::NotJudged(Cause::Evidence, why))
    }

    /// The link, for a request.
    fn linked(&self) -> Result<&Link, CallError> {
        self.dut.link().ok_or_else(|| {
            CallError::Link(oer_board_host_link::LinkError::Transport(format!(
                "the device under test `{}` has no link",
                self.role
            )))
        })
    }

    /// [`DeviceCx::request`] with its errors as the case's failure: a
    /// refusal, a payload of another type or another boot refute the case;
    /// one with a request that was not sent or got no response, a broken link or a
    /// cancellation is not judged.
    pub fn call<E: Whole>(
        &mut self,
        request: E,
        timeout: Duration,
    ) -> Result<E::Response<'static>, Failure> {
        let timeout = self.time.allows(timeout)?;
        self.request(request, timeout).map_err(failure)
    }

    /// As [`DeviceCx::call`], for an endpoint whose response borrows its octets: `told` is lent
    /// it.
    pub fn call_told<E: Endpoint, T>(
        &mut self,
        request: E,
        timeout: Duration,
        told: impl FnOnce(E::Response<'_>) -> T,
    ) -> Result<T, Failure>
    where
        for<'p> E::Response<'p>: Deserialize<'p>,
    {
        if let Some(request_id) = self.unconfirmed {
            return Err(failure(CallError::Unconfirmed { request_id }));
        }
        let timeout = self.time.allows(timeout)?;
        let result = self.link()?.call_told(&self.boot, request, timeout);
        if let Err(CallError::Unconfirmed { request_id }) = result {
            self.unconfirmed = Some(request_id);
        }
        let payload = result.map_err(failure)?;
        payload.read().map(told).map_err(failure)
    }

    /// Send `request`, whose answer opens a stream, with credit for `window` events
    /// ([`Link::open`]), with [`DeviceCx::call`]'s failures. [`DeviceCx::next`] takes them.
    pub fn open<E: Opens + Whole>(
        &mut self,
        request: E,
        window: NonZeroU16,
        timeout: Duration,
    ) -> Result<(E::Response<'static>, Stream<E>), Failure> {
        if let Some(request_id) = self.unconfirmed {
            return Err(failure(CallError::Unconfirmed { request_id }));
        }
        let timeout = self.time.allows(timeout)?;
        let result = self.link()?.open(&self.boot, request, window, timeout);
        if let Err(CallError::Unconfirmed { request_id }) = result {
            self.unconfirmed = Some(request_id);
        }
        result.map_err(failure)
    }

    /// The next event of `stream`, which `told` is lent; none where none came `within`. A stream
    /// that has ended leaves the case not judged, but one whose device runs another boot refutes
    /// it.
    pub fn next<E: Opens, T>(
        &mut self,
        stream: &mut Stream<E>,
        within: Duration,
        told: impl FnOnce(E::Event<'_>) -> T,
    ) -> Result<Option<T>, Failure>
    where
        for<'p> E::Event<'p>: Deserialize<'p>,
    {
        let within = self.time.allows(within)?;
        let event = self.link()?.next(&self.boot, stream, within);
        match event.map_err(failure)? {
            Some(event) => event.read().map(told).map(Some).map_err(failure),
            None => Ok(None),
        }
    }

    /// Send `request` without waiting, for a case that works with another
    /// device meanwhile; [`DeviceCx::wait`] takes its response. Until then
    /// the device takes no other request: it is busy with this one, and a
    /// case that never waits leaves it unconfirmed.
    pub fn post<E: Whole>(&mut self, request: E) -> Result<Posted<E>, Failure> {
        if let Some(request_id) = self.unconfirmed {
            return Err(failure(CallError::Unconfirmed { request_id }));
        }
        self.time.allows(Duration::MAX)?;
        let posted = self.link()?.post(&self.boot, request).map_err(failure)?;
        self.unconfirmed = Some(posted.request_id());
        Ok(posted)
    }

    /// Wait up to `timeout` for the response to `posted`, with
    /// [`DeviceCx::call`]'s failures; without one, the device stays
    /// unconfirmed.
    pub fn wait<E: Whole>(
        &mut self,
        posted: Posted<E>,
        timeout: Duration,
    ) -> Result<E::Response<'static>, Failure> {
        let timeout = self.time.left(timeout);
        let link = self.linked();
        let result = link.and_then(|link| link.wait(&self.boot, posted, timeout));
        if !matches!(result, Err(CallError::Unconfirmed { .. })) {
            self.unconfirmed = None;
        }
        result.map_err(failure)
    }

    /// Ask the boot that is left for its time and how deep its stacks went, unless a request of it is unanswered.
    fn ask_at_the_end(&mut self) {
        if self.unconfirmed.is_none() {
            self.dut.ask_at_the_end(&self.boot, &*self.time.clock);
        }
    }

    /// The calls that the exception which ended the start before this one left on the stack of
    /// its interrupt; none where that start ended otherwise, or in a task.
    pub fn crash_chain(&mut self, timeout: Duration) -> Result<Option<CrashChain>, Failure> {
        let evidence = self.call(oer_protocols_hil_protocol::GetBootStatus, timeout)?;
        let stack = self.call(oer_protocols_hil_protocol::GetCrashStack, timeout)?;
        Ok(examine::chain(&evidence, &stack, self.dut.functions()))
    }

    /// Reset the device through its board and continue on the new boot of
    /// the same image; its earlier boot's requests end.
    pub fn reset(&mut self) -> Result<&Boot, Failure> {
        self.ask_at_the_end();
        let boot = self
            .dut
            .reset()
            .map_err(|why| by_the_link(why.to_string()))?;
        self.boot = boot;
        self.unconfirmed = None;
        Ok(&self.boot)
    }

    /// The scenario's guest on this device's board: its console.
    fn guest(&mut self) -> Result<Box<dyn guest::Wire>, Failure> {
        self.ask_at_the_end();
        match self.dut.guest() {
            Ok(wire) => Ok(wire),
            Err(why) => {
                self.own_again()?;
                Err(Failure::NotJudged(Cause::Stand, why))
            }
        }
    }

    /// The new boot of the built image, which is written again.
    fn own_again(&mut self) -> Result<(), Failure> {
        self.boot = self
            .dut
            .own_again()
            .map_err(|why| by_the_link(why.to_string()))?;
        self.unconfirmed = None;
        Ok(())
    }

    /// Cycle the power of the board's hub port and continue on the new boot of the
    /// built image: a power-on start. The earlier boot's requests end.
    pub fn power_cycle(&mut self) -> Result<&Boot, Failure> {
        self.ask_at_the_end();
        let boot = self
            .dut
            .power_cycle()
            .map_err(|why| by_the_link(why.to_string()))?;
        self.boot = boot;
        self.unconfirmed = None;
        Ok(&self.boot)
    }

    /// Wait up to `limit` for the device to leave the boot the case is on: its console is
    /// lost, or the next boot is heard on it. How long that took;
    /// [`DeviceCx::follow_restart`] continues from there. A device that stays fails the case.
    pub fn leaves_its_boot(&mut self, limit: Duration) -> Result<Duration, Failure> {
        let boot = self.boot.boot_id;
        let left = self
            .link()?
            .left(boot, self.time.left(limit))
            .map_err(|error| by_the_link(error.to_string()))?;
        left.ok_or_else(|| {
            Failure::Fail(format!(
                "the device runs boot {boot:016x} still after {limit:?}"
            ))
        })
    }

    /// Continue on the new boot the device started by itself, as after a
    /// fault it was asked to raise, without resetting the board; the earlier
    /// boot's requests end. The same boot answering again fails the case:
    /// the device did not restart. One whose console does not answer is not
    /// judged.
    pub fn follow_restart(&mut self) -> Result<&Boot, Failure> {
        self.followed(Duration::ZERO)
    }

    /// As [`DeviceCx::follow_restart`], with nobody at the device's console for `unread` from
    /// now: it starts as on a charger.
    pub fn follow_restart_unread(&mut self, unread: Duration) -> Result<&Boot, Failure> {
        self.followed(unread)
    }

    /// The lines the device wrote in this case so far, for a case that judges one.
    pub fn heard(&mut self) -> &[LineShown] {
        self.dut.heard()
    }

    /// Continue on the boot the case is on, whose device took its console off USB and put it
    /// back: the console is opened again, a bounded number of times, and that boot has to
    /// answer. A request without an answer is not sent again. Another boot fails the case; one
    /// whose console does not answer is not judged.
    pub fn console_returned(&mut self) -> Result<(), Failure> {
        let boot = self
            .dut
            .console_returned(self.boot.boot_id)
            .map_err(by_its_boot)?;
        self.boot = boot;
        self.unconfirmed = None;
        Ok(())
    }

    fn followed(&mut self, unread: Duration) -> Result<&Boot, Failure> {
        let boot = self
            .dut
            .follow_restart(self.boot.boot_id, unread)
            .map_err(by_its_boot)?;
        self.boot = boot;
        self.unconfirmed = None;
        Ok(&self.boot)
    }
}

/// A device that went on where it was to restart, or restarted where it was to go on, refutes its case.
fn by_its_boot(why: dut::NoBoot) -> Failure {
    match why {
        dut::NoBoot::SameBoot(why) | dut::NoBoot::AnotherBoot(why) => Failure::Fail(why),
        dut::NoBoot::NotReached(why) => by_the_link(why),
    }
}

/// A device that could not be reached says nothing of itself.
const fn by_the_link(reason: String) -> Failure {
    Failure::NotJudged(Cause::Link, reason)
}

/// The failure a request's error makes of its case.
fn failure(error: CallError) -> Failure {
    match error {
        CallError::Rejected(_) | CallError::Payload { .. } | CallError::Rebooted { .. } => {
            Failure::Fail(error.to_string())
        }
        CallError::Unconfirmed { .. }
        | CallError::Gap { .. }
        | CallError::NotSent(_)
        | CallError::Link(_) => by_the_link(error.to_string()),
    }
}

/// The command line every scenario program takes.
#[derive(clap::Parser)]
struct Arguments {
    /// The device under test, by its MAC, its port or its stand-file id; without it, the
    /// one board of the image's chip, of a laboratory's those with the `dut` role. A scenario of
    /// several devices names each role's: `--board <role>=<board>`, repeated.
    #[arg(long = "board")]
    boards: Vec<String>,
    /// Go to the board itself, past the laboratory's service of this computer, which does not see it
    /// then: for a scenario of one board that needs nothing else.
    #[arg(long)]
    direct: bool,
    /// Run only this case. May be repeated.
    #[arg(long = "case")]
    cases: Vec<String>,
    /// Print the cases and exit.
    #[arg(long)]
    list: bool,
    /// How many minutes the cases may take in all, from the lease on: one that does not fit into what is left is
    /// skipped. Without it their own limits are the only ones.
    #[arg(long, value_name = "MINUTES")]
    within: Option<u32>,
    /// Print the runs that the chosen cases need, one for each build they are for, a line of JSON each, and exit:
    /// `cargo hil run` asks.
    #[arg(long, hide = true)]
    plan: bool,
    /// Be the run of this number among those, from 1 up.
    #[arg(long, hide = true, conflicts_with = "plan")]
    step: Option<usize>,
    /// Build the image without its package's default features.
    #[arg(long)]
    no_default_features: bool,
    /// Cargo features of a role's image, `<role>=<feature>`, comma-separated
    /// or repeated; a bare `<feature>` for a scenario of one device.
    #[arg(long, value_delimiter = ',')]
    features: Vec<String>,
    /// Run images that break a check, each a probe: the last line and the results
    /// file name the flag and the checks. Without it such an image is refused
    /// before a board is held.
    #[arg(long)]
    diagnostic: bool,
    /// What the code of every image is optimised for: `size`, the product's, or `speed` (level 3).
    #[arg(long, value_enum, default_value_t = stand::LevelArg::Size)]
    level: stand::LevelArg,
    /// Shuffle the ordinary code and read-only data of every image by this
    /// number, from 1 up: another placement of the same source.
    #[arg(long, value_name = "NUMBER")]
    layout_seed: Option<std::num::NonZeroU32>,
    /// Print which functions each device's hart was in during each case, by a
    /// tick every so many microseconds. The image serves `profile/sampler`.
    #[arg(
        long,
        value_name = "MICROS",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "250"
    )]
    profile: Option<u32>,
}

/// Run the cases of `scenario`'s `groups` that are for this run's build on
/// the stand, and exit with its verdict: a scenario's `main`, which lowers
/// the heap's limit (`oer_host_os_process::heap`) and then routes the stub
/// of `oer-host-os-process`. The scenario builds and checks its images in
/// this process; a program the stub starts runs without the limit.
pub fn main(scenario: &Scenario, groups: &[Group]) -> Main {
    if let Err(error) = oer_host_os_process::heap::limit(oer_host_os_process::heap::TOOL_DATA_BYTES)
    {
        eprintln!("error: the heap's limit: {error}");
        return oer_host_os_process::stub::Role::Tool(ExitCode::FAILURE);
    }
    oer_host_os_process::route(|parent| scenario_main(parent, scenario, groups))
}

fn scenario_main(
    parent: oer_host_os_process::Parent,
    scenario: &Scenario,
    groups: &[Group],
) -> ExitCode {
    let arguments = <Arguments as clap::Parser>::parse();
    if arguments.list {
        for group in groups {
            for case in group.cases {
                println!("{}\t{}", case.name, group.build);
            }
        }
        return ExitCode::SUCCESS;
    }
    let steps = match steps(scenario, groups, &arguments) {
        Ok(steps) => steps,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };
    if arguments.plan {
        for step in &steps {
            println!("{}", planned(step, groups));
        }
        return ExitCode::SUCCESS;
    }
    let (asked, names) = match arguments.step.map(|step| steps.get(step.wrapping_sub(1))) {
        None => (&arguments.features, &arguments.cases),
        Some(Some(step)) => (&step.features, &step.cases),
        Some(None) => {
            eprintln!("error: the plan has {} runs", steps.len());
            return ExitCode::from(2);
        }
    };
    let features = match build::RoleFeatures::parse(scenario, asked) {
        Ok(features) => features,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };
    let selected = match build::select(scenario, groups, &features, names) {
        Ok(selected) => selected,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };
    let _signals = match oer_host_os_process::install_signal_handlers() {
        Ok(signals) => signals,
        Err(error) => {
            eprintln!("error: cannot install the signal handlers: {error}");
            return ExitCode::from(2);
        }
    };
    let mut out = std::io::stdout();
    let profiled = arguments
        .profile
        .map(|micros| Duration::from_micros(micros.into()))
        .or(scenario.profile);
    let ran;
    let broken = oer_build_image_build::images::WhenBroken::by_flag(arguments.diagnostic);
    let choice = stand::Choice {
        features,
        default_features: !arguments.no_default_features,
        broken,
        level: arguments.level.into(),
        layout_seed: arguments.layout_seed,
    };
    let selection = stand::Selection {
        boards: arguments.boards.clone(),
        needs: build::needs(groups, &selected),
        asked: match arguments.direct {
            true => oer_lab_access::Asked::Direct,
            false => oer_lab_access::Asked::Nothing,
        },
    };
    let within = arguments
        .within
        .map(|minutes| Duration::from_secs(u64::from(minutes).saturating_mul(60)));
    let (outcomes, ended, cleanup) =
        match stand::Session::open(parent, scenario, &selection, &choice) {
            Ok(mut session) => {
                let links = session
                    .devices_mut()
                    .iter_mut()
                    .map(stand::SessionDevice::take_link)
                    .collect::<Vec<_>>();
                let (run, links) = {
                    let session: &stand::Session = &session;
                    let root = session.root();
                    let devices = session.devices();
                    // The code of each device, whose functions a profile names.
                    let codes = devices
                        .iter()
                        .map(|device| {
                            profiled?;
                            profile::code(root, device.chip(), device.elfs())
                                .inspect_err(|error| eprintln!("hil: no profile: {error}"))
                                .ok()
                        })
                        .collect::<Vec<_>>();
                    let mut duts = devices
                        .iter()
                        .zip(links)
                        .zip(&codes)
                        .map(|((device, link), code)| {
                            dut::Dut::new(
                                link,
                                device.board(),
                                device.image_crc32(),
                                device.built().clone(),
                                dut::RECONNECT,
                            )
                            .with_images(device.images())
                            .with_texts(device.texts())
                            .with_bounds(device.bounds().clone())
                            .with_profile(
                                profiled
                                    .zip(code.as_ref())
                                    .map(|(period, code)| profile::Profile::new(period, code)),
                            )
                        })
                        .collect::<Vec<_>>();
                    let run = run::cases(
                        &mut duts,
                        scenario,
                        (&selected, within),
                        session.equipment(),
                        &mut out,
                        &mut std::io::stderr(),
                    );
                    (
                        run,
                        duts.into_iter()
                            .map(dut::Dut::into_link)
                            .collect::<Vec<_>>(),
                    )
                };
                let boards = session
                    .devices()
                    .iter()
                    .map(|device| run::Ran {
                        board: device.board_id().to_owned(),
                        built: device.built().clone(),
                        level: choice.level,
                        layout_seed: device.layout_seed(),
                        elfs: device
                            .elfs()
                            .iter()
                            .filter_map(|(_, elf)| elf.file_name())
                            .map(|name| name.to_string_lossy().into_owned())
                            .collect(),
                        broken: device.broken().to_vec(),
                    })
                    .collect::<Vec<_>>();
                ran = Some((
                    session.equipment().results(),
                    session.source().clone(),
                    boards,
                    run.measurements,
                ));
                let cleanup = session.finish(links, &run.endings);
                let cleanup = cleanup.released(session.release());
                (run.outcomes, run.ended, Some(cleanup))
            }
            Err(error) => {
                let ended = Ended::by(Cause::Stand, error.to_string());
                println!("the run did not begin: {}", ended.reason);
                // The record of a run without a device: where it cannot be kept, that is said already.
                ran = stand::unopened(parent, scenario)
                    .ok()
                    .map(|(path, source)| (path, source, Vec::new(), Vec::new()));
                let skipped = |case: &&Case| run::skipped(case, "the run did not begin");
                (selected.iter().map(skipped).collect(), Some(ended), None)
            }
        };
    let boards = ran
        .as_ref()
        .map_or(&[][..], |(_, _, boards, _)| boards.as_slice());
    let verdict = run::summary(
        scenario,
        (boards, broken),
        (&outcomes, ended.as_ref()),
        cleanup.as_ref(),
        &mut out,
    );
    if let Some((path, source, boards, measurements)) = ran {
        let mut results = run::results(&source, scenario, &boards, &outcomes, &measurements);
        let told =
            |ended: &Ended| serde_json::json!({ "cause": ended.cause, "reason": ended.reason });
        results
            .rest
            .insert("ended".to_owned(), ended.as_ref().map(told).into());
        results.rest.insert(
            "cleanup".to_owned(),
            cleanup
                .as_ref()
                .and_then(Cleanup::problem)
                .map_or(serde_json::Value::from("clean"), serde_json::Value::from),
        );
        results
            .rest
            .insert("diagnostic".to_owned(), arguments.diagnostic.into());
        results
            .rest
            .insert("verdict".to_owned(), verdict.word().into());
        write_results(&path, &results);
    }
    ExitCode::from(verdict.exit_code())
}

/// The runs that `arguments` ask for: one for each build that their cases are for, or the one whose features they
/// name.
fn steps(
    scenario: &Scenario,
    groups: &[Group],
    arguments: &Arguments,
) -> Result<Vec<build::Step>, String> {
    if arguments.features.is_empty() {
        return build::walk(groups, &arguments.cases);
    }
    let features = build::RoleFeatures::parse(scenario, &arguments.features)?;
    let cases = build::select(scenario, groups, &features, &arguments.cases)?;
    let named = arguments
        .features
        .iter()
        .filter(|feature| !feature.is_empty());
    Ok(vec![build::Step {
        features: named.cloned().collect(),
        cases: cases.iter().map(|case| case.name.to_owned()).collect(),
    }])
}

/// A line of the plan, which `cargo hil run` reads.
fn planned(step: &build::Step, groups: &[Group]) -> serde_json::Value {
    let build = match step.features.as_slice() {
        [] => "as it is".to_owned(),
        features => features.join(" "),
    };
    serde_json::json!({
        "build": build,
        "cases": step.cases,
        "seconds": step.at_the_most(groups).as_secs(),
    })
}

/// Write `results` to the run's results file `path` and print where; a file
/// that cannot be written is reported, never the run's verdict.
fn write_results(path: &std::path::Path, results: &run::ResultsFile) {
    let written = stand::new_file(path).and_then(|mut file| {
        use std::io::Write as _;
        serde_json::to_writer_pretty(&mut file, results)?;
        writeln!(file)
    });
    match written {
        Ok(()) => println!("results: {}", path.display()),
        Err(error) => eprintln!(
            "hil: the results file {} was not written: {error}",
            path.display()
        ),
    }
}

#[cfg(test)]
mod tests;
