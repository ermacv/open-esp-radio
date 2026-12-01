//! Closed hardware routes; all dispatch is static or an enum match.
use super::{Failure, Job, Step};
#[cfg(test)]
use crate::analog::pbus::{PhyPbusHardwareBinding, PhyPbusHardwareObservation};
use crate::calibration::cold::{PhyColdI2cError, PhyColdI2cObservation, PhyColdI2cTransaction};
use oer_portable_time::Instant;

pub(crate) trait Registers {
    fn advance<
        D: super::super::wait::PhyShortDelay,
        C: oer_portable_clock::Clock + oer_portable_settle::SettleCounter,
    >(
        &mut self,
        job: &mut Job<'_>,
        clock: &C,
        now: Instant,
    ) -> Step;
    fn advance_power<
        D: super::super::wait::PhyShortDelay,
        C: oer_portable_clock::Clock + oer_portable_settle::SettleCounter,
    >(
        &mut self,
        _child: &mut crate::tracking::parameters::PhyParamTrackingTxPowerTransition<'_>,
        _gain: &mut super::power::Cursor,
        _action: crate::tracking::power::PhyTxPowerTrackingAction,
        _clock: &C,
        _measured: bool,
    ) -> Step {
        Step::Failure(Failure::Binding)
    }
    #[cfg(target_arch = "riscv32")]
    fn rfpll_atom<
        D: super::super::wait::PhyShortDelay,
        C: oer_portable_clock::Clock + ?Sized + oer_portable_settle::SettleCounter,
    >(
        &mut self,
        clock: &C,
        binding: crate::analog::rfpll::RfpllFrequencyExternalBinding,
    ) -> Result<crate::analog::rfpll::RfpllFrequencyCompletion, Failure>;
    fn i2c_status(&mut self) -> u8;
}
pub(super) enum Io<'a> {
    #[cfg(target_arch = "riscv32")]
    Shared(oer_chips_esp32s31_hal::radio::domain::PhyHardware<'a>),
    #[cfg(test)]
    Test(&'a mut super::tests::Io),
}
#[cfg(target_arch = "riscv32")]
impl Registers for oer_chips_esp32s31_hal::radio::domain::PhyHardware<'_> {
    fn advance<
        D: super::super::wait::PhyShortDelay,
        C: oer_portable_clock::Clock + oer_portable_settle::SettleCounter,
    >(
        &mut self,
        job: &mut Job<'_>,
        clock: &C,
        now: Instant,
    ) -> Step {
        job.advance_one::<D, _>(Io::Shared(self.reborrow()), clock, now)
    }
    fn advance_power<
        D: super::super::wait::PhyShortDelay,
        C: oer_portable_clock::Clock + oer_portable_settle::SettleCounter,
    >(
        &mut self,
        child: &mut crate::tracking::parameters::PhyParamTrackingTxPowerTransition<'_>,
        gain: &mut super::power::Cursor,
        action: crate::tracking::power::PhyTxPowerTrackingAction,
        clock: &C,
        measured: bool,
    ) -> Step {
        super::power::advance::<D, _>(
            &mut Io::Shared(self.reborrow()),
            child,
            gain,
            action,
            clock,
            measured,
        )
        .unwrap_or_else(Step::Failure)
    }
    fn rfpll_atom<
        D: super::super::wait::PhyShortDelay,
        C: oer_portable_clock::Clock + ?Sized + oer_portable_settle::SettleCounter,
    >(
        &mut self,
        clock: &C,
        binding: crate::analog::rfpll::RfpllFrequencyExternalBinding,
    ) -> Result<crate::analog::rfpll::RfpllFrequencyCompletion, Failure> {
        Io::Shared(self.reborrow()).rfpll_frequency::<D, _>(clock, binding)
    }
    fn i2c_status(&mut self) -> u8 {
        Io::Shared(self.reborrow()).i2c_status()
    }
}

impl Io<'_> {
    /// Keep channel's large command/completion values out of the shared dispatcher.
    #[inline(never)]
    pub(super) fn channel<
        D: super::super::wait::PhyShortDelay,
        C: oer_portable_clock::Clock + oer_portable_settle::SettleCounter,
    >(
        &mut self,
        clock: &C,
        binding: &mut Option<crate::channel::PhyChipChannelExternalBinding>,
        completion: &mut Option<crate::channel::PhyChipChannelCompletion>,
        gain: &mut super::channel_gain::Cursor,
    ) -> Result<bool, Failure> {
        if let Some(crate::channel::PhyChipChannelExternalBinding::Mmio(command)) = binding.as_ref()
            && let Some(image) = command.tx_gain_image()
        {
            if gain.advance(self, image)? {
                *binding = None;
                *completion = Some(crate::channel::PhyChipChannelCompletion::TxGainPublished);
            }
            return Ok(false);
        }
        self.channel_direct::<D, _>(clock, binding, completion)
    }

    /// The original channel command/completion body keeps its own poll frame.
    #[inline(never)]
    #[cfg_attr(
        not(target_arch = "riscv32"),
        expect(
            clippy::extra_unused_type_parameters,
            reason = "`D` is the chip build's short delay; the host build has no direct route"
        )
    )]
    fn channel_direct<
        D: super::super::wait::PhyShortDelay,
        C: oer_portable_clock::Clock + oer_portable_settle::SettleCounter,
    >(
        &mut self,
        clock: &C,
        binding: &mut Option<crate::channel::PhyChipChannelExternalBinding>,
        completion: &mut Option<crate::channel::PhyChipChannelCompletion>,
    ) -> Result<bool, Failure> {
        let binding = binding.take().ok_or(Failure::Binding)?;
        #[cfg(target_arch = "riscv32")]
        fn apply<
            D: super::super::wait::PhyShortDelay,
            C: oer_portable_clock::Clock + oer_portable_settle::SettleCounter,
        >(
            clock: &C,
            registers: &mut (impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess + Registers),
            binding: crate::channel::PhyChipChannelExternalBinding,
        ) -> Result<crate::channel::PhyChipChannelCompletion, Failure> {
            crate::target_port::calibration::complete_channel_direct::<D, _, _, _>(
                clock,
                binding,
                &mut (),
                registers,
                &mut crate::target_port::NoopPhyTargetObserver,
            )
            .map_err(Failure::Target)
        }
        #[cfg(not(target_arch = "riscv32"))]
        let _ = (clock, binding);
        let result = match self {
            #[cfg(target_arch = "riscv32")]
            Self::Shared(registers) => apply::<D, _>(clock, registers, binding),
            #[cfg(test)]
            Self::Test(..) => Err(Failure::Binding),
        }?;
        let waiting = matches!(
            result,
            crate::channel::PhyChipChannelCompletion::FrequencyReadyObserved { ready: false }
        );
        *completion = Some(result);
        Ok(waiting)
    }
    pub(super) fn frequency<
        D: super::super::wait::PhyShortDelay,
        C: oer_portable_clock::Clock + oer_portable_settle::SettleCounter,
    >(
        &mut self,
        clock: &C,
        binding: crate::analog::rfpll::RfpllFrequencyExternalBinding,
    ) -> Result<crate::analog::rfpll::RfpllFrequencyCompletion, Failure> {
        #[cfg(not(any(target_arch = "riscv32", test)))]
        let _ = (clock, binding);
        #[cfg(test)]
        if let crate::analog::rfpll::RfpllFrequencyExternalBinding::I2c(mut binding) = binding {
            super::rfpll::direct_i2c(
                self,
                clock,
                binding.transaction_mut(),
                None,
                false,
                super::rfpll::I2cBoundary::Transaction,
            )?;
            return binding.into_completion().map_err(|_| Failure::Binding);
        }
        match self {
            #[cfg(target_arch = "riscv32")]
            Self::Shared(_) => self.rfpll_frequency::<D, _>(clock, binding),
            #[cfg(test)]
            Self::Test(io) => io.frequency::<D>(binding),
        }
    }
    pub(super) fn gain_base(
        &mut self,
        action: crate::tracking::power::PhyTxPowerTrackingAction,
    ) -> Result<u8, Failure> {
        #[cfg(not(test))]
        let _ = action;
        match self {
            #[cfg(target_arch = "riscv32")]
            Self::Shared(registers) => Ok(
                oer_chips_esp32s31_hal::radio::phy::memory::read_table_memory_base_index(registers),
            ),
            #[cfg(test)]
            Self::Test(io) => io.power_gain_base(action),
        }
    }

    pub(super) fn channel_gain_base(&mut self) -> Result<u8, Failure> {
        match self {
            #[cfg(target_arch = "riscv32")]
            Self::Shared(registers) => Ok(
                oer_chips_esp32s31_hal::radio::phy::memory::read_table_memory_base_index(registers),
            ),
            #[cfg(test)]
            Self::Test(io) => io.channel_gain_base(),
        }
    }

    pub(super) fn gain_entry(
        &mut self,
        entry: oer_chips_esp32s31_hal::types::PhyGainMemoryEntry,
    ) -> Result<(), Failure> {
        match self {
            #[cfg(target_arch = "riscv32")]
            Self::Shared(registers) => {
                oer_chips_esp32s31_hal::radio::phy::memory::program_gain_memory_entry(
                    registers, entry,
                );
                Ok(())
            }
            #[cfg(test)]
            Self::Test(io) => io.power_gain_entry(entry),
        }
    }

    pub(super) fn power(
        &mut self,
        binding: crate::tracking::power::ControlBinding,
    ) -> Result<crate::tracking::power::PhyTxPowerTrackingCompletion, Failure> {
        match self {
            #[cfg(target_arch = "riscv32")]
            Self::Shared(registers) => Ok(binding.execute_target(registers)),
            #[cfg(test)]
            Self::Test(io) => io.power(binding),
        }
    }

    #[cfg(target_arch = "riscv32")]
    #[inline(always)]
    fn rfpll_frequency<
        D: super::super::wait::PhyShortDelay,
        C: oer_portable_clock::Clock + ?Sized + oer_portable_settle::SettleCounter,
    >(
        &mut self,
        clock: &C,
        binding: crate::analog::rfpll::RfpllFrequencyExternalBinding,
    ) -> Result<crate::analog::rfpll::RfpllFrequencyCompletion, Failure> {
        use crate::analog::rfpll::{
            RfpllFrequencyAction as Action, RfpllFrequencyCompletion as Completion,
            RfpllFrequencyExternalBinding as Binding,
        };
        match binding {
            Binding::I2c(mut binding) => {
                super::rfpll::direct_i2c(
                    self,
                    clock,
                    binding.transaction_mut(),
                    None,
                    false,
                    super::rfpll::I2cBoundary::Transaction,
                )?;
                binding.into_completion().map_err(|_| Failure::Binding)
            }
            Binding::Timer(binding) => {
                let limit = crate::executor::wait::short_limit::<D>(u64::from(binding.micros()))
                    .ok_or(Failure::Target(
                        crate::target_executor::PhyTargetPortError::HardwareCapabilityUnavailable,
                    ))?;
                D::settle(clock, limit);
                Ok(binding.into_completion())
            }
            Binding::Mmio(binding) => {
                if matches!(binding.action(), Action::ReadChannelReady { samples } if samples >= crate::target_port::CHANNEL_READY_SAMPLE_LIMIT)
                {
                    return Ok(Completion::ChannelReadyTimedOut);
                }
                Ok(match self {
                    Self::Shared(registers) => binding.execute_target(registers),
                    #[cfg(test)]
                    Self::Test(..) => return Err(Failure::Binding),
                })
            }
        }
    }
    /// Execute at most one bus command, retaining partial helper/transaction
    /// state across the waker checkpoint. Memory entries remain whole.
    #[inline(never)]
    pub(super) fn advance_rfpll<
        D: super::super::wait::PhyShortDelay,
        C: oer_portable_clock::Clock + oer_portable_settle::SettleCounter,
    >(
        &mut self,
        clock: &C,
        run: &mut super::rfpll::Run<'_>,
        settle_at: &mut Instant,
        observed: bool,
    ) -> Result<Step, Failure> {
        use crate::{
            analog::{
                frequency::PhyFrequencyCapMemoryAction as Memory, i2c::analog_i2c,
                rfpll::RfpllCapacitorCode,
            },
            calibration::cold::{
                PhyColdI2cAction as I2c, PhyColdI2cOutcome as Done, PhyColdI2cRequest as Request,
            },
            tracking::{
                observation::{RfpllCommand as Kind, RfpllCommandSample},
                rfpll::{Action, Completion, search},
            },
        };
        let mut action = run.cursor.action();
        if let Action::Search(search::Action::DelayMicros(micros)) = action {
            let remaining = settle_at
                .saturating_duration_since(super::rfpll::clock_now(clock))
                .as_micros();
            if remaining > u64::from(micros) {
                return Err(Failure::Binding);
            }
            if remaining != 0 {
                let limit =
                    crate::executor::wait::short_limit::<D>(remaining).ok_or(Failure::Binding)?;
                D::settle(clock, limit);
                // A test build has one route, the tests' own.
                #[cfg(test)]
                {
                    let Self::Test(io) = self;
                    io.rfpll::<D>(Action::Search(search::Action::DelayMicros(
                        remaining as u32,
                    )))?;
                }
            }
            run.cursor
                .advance(Completion::Search(search::Completion::DelayElapsed(micros)))?;
            action = run.cursor.action();
        }
        let sample;
        let completion = match action {
            Action::Search(search_action) => {
                if matches!(search_action, search::Action::Complete(_)) {
                    return Ok(Step::Complete);
                }
                if run.transaction.is_none() {
                    let request = match search_action {
                        search::Action::ReadInitialCap if run.phase == 0 => {
                            Request::read_byte(analog_i2c::rfpll::calibrated_capacitor_low::ADDRESS)
                        }
                        search::Action::ReadInitialCap => Request::read_field(
                            analog_i2c::rfpll::lock_status::CALIBRATED_CAPACITOR_HIGH,
                        ),
                        search::Action::EnableSearch => Request::write_field(placed!(
                            analog_i2c::rfpll::capacitor_search_enable::CAPACITOR_SEARCH_ENABLE,
                            1
                        )),
                        search::Action::WriteCap(requested) => {
                            let code = RfpllCapacitorCode::from_request(requested)
                                .ok_or(Failure::Binding)?;
                            if run.phase == 0 {
                                Request::write_byte(
                                    analog_i2c::rfpll::capacitor_low::ADDRESS,
                                    code.low_byte(),
                                )
                            } else {
                                Request::write_field(code.high_field())
                            }
                        }
                        search::Action::ReadStatus => Request::read_field(
                            analog_i2c::rfpll::capacitor_search_status::CAPACITOR_SEARCH_STATUS,
                        ),
                        _ => return Err(Failure::Binding),
                    };
                    run.transaction = Some(PhyColdI2cTransaction::new(request));
                }
                let transaction = run.transaction.as_mut().ok_or(Failure::Binding)?;
                let writing = matches!(transaction.action(), I2c::StartWrite { .. });
                let kind = match search_action {
                    search::Action::ReadInitialCap if run.phase == 0 => Kind::InitialLow,
                    search::Action::ReadInitialCap => Kind::InitialHigh,
                    search::Action::EnableSearch if writing => Kind::EnableWrite,
                    search::Action::EnableSearch => Kind::EnableRead,
                    search::Action::WriteCap(_) if run.phase == 0 => Kind::CapLow,
                    search::Action::WriteCap(_) if writing => Kind::CapHighWrite,
                    search::Action::WriteCap(_) => Kind::CapHighRead,
                    search::Action::ReadStatus => Kind::Status,
                    _ => return Err(Failure::Binding),
                };
                // A test build has one route, the tests' own.
                #[cfg(test)]
                {
                    let Self::Test(io) = self;
                    io.prepare_rfpll_command(kind);
                }
                sample = super::rfpll::direct_i2c(
                    self,
                    clock,
                    transaction,
                    Some(kind),
                    observed,
                    super::rfpll::I2cBoundary::Command,
                )?;
                let outcome = match transaction.action() {
                    I2c::Complete(outcome) => outcome,
                    // A masked read owns its captured byte until the next poll
                    // publishes the write through this same typed transaction.
                    I2c::StartWrite { .. } => return Ok(Step::Rfpll(sample)),
                    _ => return Err(Failure::Binding),
                };
                run.transaction = None;
                let done = match (search_action, outcome) {
                    (search::Action::ReadInitialCap, Done::Read { value, .. })
                        if run.phase == 0 =>
                    {
                        run.low = value;
                        run.phase = 1;
                        return Ok(Step::Rfpll(sample));
                    }
                    (search::Action::ReadInitialCap, Done::Read { value, .. }) => {
                        search::Completion::InitialCap(u16::from(run.low) | (u16::from(value) << 8))
                    }
                    (search::Action::EnableSearch, Done::Written { .. }) => {
                        search::Completion::SearchEnabled
                    }
                    (search::Action::WriteCap(_), Done::Written { .. }) if run.phase == 0 => {
                        run.phase = 1;
                        return Ok(Step::Rfpll(sample));
                    }
                    (search::Action::WriteCap(requested), Done::Written { .. }) => {
                        search::Completion::CapWritten(requested)
                    }
                    (search::Action::ReadStatus, Done::Read { value, .. }) => {
                        search::Completion::Status(match value {
                            0 => search::Status::Accepted,
                            1 => search::Status::Increase,
                            2 => search::Status::Decrease,
                            3 => search::Status::Other,
                            _ => return Err(Failure::Binding),
                        })
                    }
                    _ => return Err(Failure::Binding),
                };
                // A test build has one route, the tests' own.
                #[cfg(test)]
                {
                    let Self::Test(io) = self;
                    io.rfpll::<D>(action)?;
                }
                Completion::Search(done)
            }
            Action::Memory(memory) => {
                let kind = if matches!(memory, Memory::RestoreChannelIndex { .. }) {
                    Kind::Restore
                } else {
                    Kind::Memory
                };
                let started = observed.then(|| super::rfpll::clock_now(clock));
                let mut done = self.rfpll_memory(memory)?;
                run.cursor.advance(Completion::Memory(done))?;
                // A read entry is written in the same atom, unless its
                // corrected code left the range and the walk went on.
                if let (
                    Memory::ReadMemory { .. },
                    Action::Memory(next @ Memory::WriteMemory { .. }),
                ) = (memory, run.cursor.action())
                {
                    done = self.rfpll_memory(next)?;
                    run.cursor.advance(Completion::Memory(done))?;
                }
                return Ok(Step::Rfpll(RfpllCommandSample::elapsed(
                    kind,
                    started,
                    &super::rfpll::OutlinedClock(clock),
                )));
            }
            Action::Complete(_) => return Ok(Step::Complete),
        };
        // The minimum starts only after all writes and their completion edges.
        let written_at = matches!(action, Action::Search(search::Action::WriteCap(_)))
            .then(|| super::rfpll::clock_now(clock));
        run.cursor.advance(completion)?;
        run.phase = 0;
        if let (Some(at), Action::Search(search::Action::DelayMicros(micros))) =
            (written_at, run.cursor.action())
        {
            *settle_at = at
                .checked_add(oer_portable_time::Duration::from_micros(u64::from(micros)))
                .ok_or(Failure::DeadlineOverflow)?;
        }
        Ok(Step::Rfpll(sample))
    }

    fn rfpll_memory(
        &mut self,
        action: crate::analog::frequency::PhyFrequencyCapMemoryAction,
    ) -> Result<crate::analog::frequency::PhyFrequencyCapMemoryCompletion, Failure> {
        match self {
            #[cfg(target_arch = "riscv32")]
            Self::Shared(registers) => {
                crate::target_port::rfpll::complete_memory(registers, action)
                    .map_err(Failure::Target)
            }
            #[cfg(test)]
            Self::Test(io) => {
                let crate::tracking::rfpll::Completion::Memory(done) = io
                    .rfpll::<super::tests::TestDelay>(crate::tracking::rfpll::Action::Memory(
                        action,
                    ))?
                else {
                    return Err(Failure::Binding);
                };
                Ok(done)
            }
        }
    }

    fn i2c_status(&mut self) -> u8 {
        #[cfg(target_arch = "riscv32")]
        fn sample(registers: &impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess) -> u8 {
            use oer_chips_esp32s31_hal::radio::phy::i2c::{Host, sample_master_reset_busy};
            u8::from(sample_master_reset_busy(registers, Host::Host0))
                | (u8::from(sample_master_reset_busy(registers, Host::Host1)) << 1)
        }
        match self {
            #[cfg(target_arch = "riscv32")]
            Self::Shared(registers) => sample(registers),
            #[cfg(test)]
            Self::Test(io) => Registers::i2c_status(*io),
        }
    }
    #[inline(never)]
    pub(super) fn i2c(
        &mut self,
        transaction: &mut PhyColdI2cTransaction,
        start: bool,
    ) -> Result<PhyColdI2cObservation, Failure> {
        #[cfg(target_arch = "riscv32")]
        fn apply(
            registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
            transaction: &mut PhyColdI2cTransaction,
            start: bool,
        ) -> Result<PhyColdI2cObservation, Failure> {
            if start {
                match transaction.start_target(registers) {
                    Ok(()) => Ok(PhyColdI2cObservation::EdgeConsumed),
                    Err(PhyColdI2cError::BusyAtStart) => Ok(PhyColdI2cObservation::StillPending),
                    Err(_) => Err(Failure::Binding),
                }
            } else {
                transaction
                    .observe_target_edge(registers)
                    .map_err(|_| Failure::Binding)
            }
        }
        match self {
            #[cfg(target_arch = "riscv32")]
            Self::Shared(registers) => apply(registers, transaction, start),
            #[cfg(test)]
            Self::Test(io) => {
                if start {
                    io.start_i2c(transaction).map(|started| {
                        if started {
                            PhyColdI2cObservation::EdgeConsumed
                        } else {
                            PhyColdI2cObservation::StillPending
                        }
                    })
                } else {
                    io.sample_i2c(transaction)
                }
            }
        }
    }
    #[cfg(test)]
    pub(super) fn pbus(
        &mut self,
        binding: &mut PhyPbusHardwareBinding,
        start: bool,
    ) -> Result<PhyPbusHardwareObservation, Failure> {
        #[cfg(target_arch = "riscv32")]
        fn apply(
            registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
            binding: &mut PhyPbusHardwareBinding,
            start: bool,
        ) -> Result<PhyPbusHardwareObservation, Failure> {
            if start {
                binding
                    .start_target(registers)
                    .map_err(|_| Failure::Binding)?;
                Ok(PhyPbusHardwareObservation::EdgeConsumed)
            } else {
                binding
                    .observe_target_edge(registers)
                    .map_err(|_| Failure::Binding)
            }
        }
        match self {
            #[cfg(target_arch = "riscv32")]
            Self::Shared(registers) => apply(registers, binding, start),
            #[cfg(test)]
            Self::Test(io) => {
                if start {
                    io.start_pbus(binding)
                        .map(|()| PhyPbusHardwareObservation::EdgeConsumed)
                } else {
                    io.sample_pbus(binding)
                }
            }
        }
    }
    pub(super) fn temperature_code(&mut self) -> u8 {
        match self {
            #[cfg(target_arch = "riscv32")]
            Self::Shared(registers) => {
                oer_chips_esp32s31_hal::radio::phy::temperature::read_code(registers)
            }
            #[cfg(test)]
            Self::Test(io) => io.temperature_code(),
        }
    }
    #[cfg(test)]
    pub(super) fn pbus_control<K: oer_portable_settle::SettleCounter + ?Sized>(
        &mut self,
        counter: &K,
        work_mode: bool,
    ) -> Result<bool, Failure> {
        #[cfg(target_arch = "riscv32")]
        fn apply<K: oer_portable_settle::SettleCounter + ?Sized>(
            registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
            counter: &K,
            work_mode: bool,
        ) -> Result<bool, Failure> {
            use crate::RomShortDelay;
            use oer_chips_esp32s31_hal::radio::phy::agc;
            if !work_mode {
                oer_chips_family_radio_phy::pbus::configure_debug_mode(
                    &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
                );
                return Ok(false);
            }
            let settled = oer_chips_family_radio_phy::pbus::configure_work_mode(
                &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
            );
            if settled {
                RomShortDelay::settle(counter, crate::executor::wait::SETTLE_ONE_MICRO);
                agc::configure_pbus_work_mode_pulse(registers);
                RomShortDelay::settle(counter, crate::executor::wait::SETTLE_TWO_MICROS);
                agc::clear_pbus_work_mode_pulse(registers);
            }
            Ok(settled)
        }
        match self {
            #[cfg(target_arch = "riscv32")]
            Self::Shared(registers) => apply(registers, counter, work_mode),
            #[cfg(test)]
            Self::Test(io) => {
                let _ = counter;
                io.clear_pbus_control(work_mode)
            }
        }
    }
}
