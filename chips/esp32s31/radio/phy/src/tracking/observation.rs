//! Bounded timing observations of selected tracking operations.
//!
//! Timings include waits and nested children: parent and child totals must not
//! be summed as exclusive CPU or RF time. Completion means the operation's
//! completion was accepted, not that RF quality or protocol restoration passed.
//! An abandoned future leaves a started operation without a terminal event.

/// RFPLL helper command whose complete publication/readiness fits one poll.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum RfpllCommand {
    InitialLow,
    InitialHigh,
    EnableRead,
    EnableWrite,
    CapLow,
    CapHighRead,
    CapHighWrite,
    Status,
    /// The memory's correction, whole, with its channel index restored.
    Memory,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RfpllCommandSample {
    pub command: RfpllCommand,
    pub publication_micros: u16,
    pub readiness_micros: u16,
    pub invalid: bool,
}
impl RfpllCommandSample {
    #[inline(never)]
    pub(crate) fn intervals(
        command: RfpllCommand,
        started: oer_portable_time::Instant,
        published: oer_portable_time::Instant,
        finished: oer_portable_time::Instant,
    ) -> Self {
        let publication = published
            .checked_duration_since(started)
            .and_then(|d| u16::try_from(d.as_micros()).ok());
        let readiness = finished
            .checked_duration_since(published)
            .and_then(|d| u16::try_from(d.as_micros()).ok());
        Self {
            command,
            publication_micros: publication.unwrap_or(0),
            readiness_micros: readiness.unwrap_or(0),
            invalid: publication.is_none() || readiness.is_none(),
        }
    }
    pub(crate) fn elapsed<C: oer_portable_clock::Clock>(
        command: RfpllCommand,
        started: Option<oer_portable_time::Instant>,
        clock: &C,
    ) -> Self {
        if let Some(at) = started {
            let finished = clock.now();
            Self::intervals(command, at, finished, finished)
        } else {
            Self {
                command,
                publication_micros: 0,
                readiness_micros: 0,
                invalid: false,
            }
        }
    }
}

/// Correlated breakdown of the worst poll for one RFPLL command. The residual
/// poll minus publication/readiness is engine/model/observer overhead.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RfpllCommandMaximum {
    pub poll_micros: u16,
    pub publication_micros: u16,
    pub readiness_micros: u16,
}
/// Observer-owned bounded diagnostics; the admitted future borrows this store.
#[derive(Debug, Default)]
pub struct RfpllEngineTrace {
    pub commands: [RfpllCommandMaximum; 9],
    pub invalid: bool,
}
impl RfpllEngineTrace {
    fn prepare(&mut self, sample: RfpllCommandSample) -> Option<&mut RfpllCommandMaximum> {
        self.invalid |= sample.invalid;
        self.commands.get_mut(sample.command as usize)
    }
}
impl RfpllCommandMaximum {
    fn record(&mut self, sample: RfpllCommandSample, elapsed: u16) {
        if elapsed >= self.poll_micros {
            *self = Self {
                poll_micros: elapsed,
                publication_micros: sample.publication_micros,
                readiness_micros: sample.readiness_micros,
            };
        }
    }
}

/// Maximum cost of gain setup, one record calculation and one publication.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct GainTiming {
    pub lower_micros: u16,
    pub arithmetic_micros: u16,
    pub publication_micros: u16,
}

/// Clock-free aggregate of actual engine polls and timer resumes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EngineTiming {
    pub polls: u16,
    pub pending: u16,
    pub total_micros: u32,
    pub maximum_micros: u32,
    pub resumes: u16,
    pub lateness_micros: u32,
    pub maximum_lateness_micros: u32,
    pub ready_edges: u16,
    pub maximum_ready_micros: u32,
    pub invalid: bool,
}
impl EngineTiming {
    /// Update the bounded event counters before taking the final poll stamp.
    /// Only the final duration sum/max stores follow that stamp.
    #[inline(never)]
    pub(crate) fn poll_finished<C: oer_portable_clock::Clock>(
        &mut self,
        clock: &C,
        started: oer_portable_time::Instant,
        pending: bool,
        resumed: Option<(oer_portable_time::Instant, oer_portable_time::Instant)>,
        ready_elapsed: Option<oer_portable_time::Duration>,
        rfpll: Option<(&mut RfpllEngineTrace, RfpllCommandSample)>,
    ) -> oer_portable_time::Instant {
        fn increment(total: &mut u16, invalid: &mut bool) {
            if let Some(next) = total.checked_add(1) {
                *total = next;
            } else {
                *invalid = true;
            }
        }
        fn add(total: &mut u32, amount: u32, invalid: &mut bool) {
            if let Some(next) = total.checked_add(amount) {
                *total = next;
            } else {
                *invalid = true;
            }
        }
        increment(&mut self.polls, &mut self.invalid);
        if pending {
            increment(&mut self.pending, &mut self.invalid);
        }
        if let Some((deadline, at)) = resumed {
            if let Some(late) = at
                .checked_duration_since(deadline)
                .and_then(|d| u32::try_from(d.as_micros()).ok())
            {
                increment(&mut self.resumes, &mut self.invalid);
                add(&mut self.lateness_micros, late, &mut self.invalid);
                self.maximum_lateness_micros = self.maximum_lateness_micros.max(late);
            } else {
                self.invalid = true;
            }
        }
        if let Some(elapsed) = ready_elapsed {
            if let Ok(elapsed) = u32::try_from(elapsed.as_micros()) {
                increment(&mut self.ready_edges, &mut self.invalid);
                self.maximum_ready_micros = self.maximum_ready_micros.max(elapsed);
            } else {
                self.invalid = true;
            }
        }
        let command = rfpll.and_then(|(trace, sample)| Some((trace.prepare(sample)?, sample)));
        // Includes the event/overflow/ready/command accounting above. No observer,
        // formatter or report runs inside this measured interval.
        let finished = clock.now();
        if let Some(elapsed) = finished
            .checked_duration_since(started)
            .and_then(|d| u32::try_from(d.as_micros()).ok())
        {
            add(&mut self.total_micros, elapsed, &mut self.invalid);
            self.maximum_micros = self.maximum_micros.max(elapsed);
            if let Some((row, sample)) = command {
                if let Ok(elapsed) = u16::try_from(elapsed) {
                    row.record(sample, elapsed);
                } else {
                    self.invalid = true;
                }
            }
        } else {
            self.invalid = true;
        }
        finished
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Operation {
    Rfpll,
    WifiPower,
    WifiI2c,
    Calibration,
    Temperature,
    PbusClear,
    Dcode,
    RxGain,
    ChannelRestore,
    ForceTxRx,
    TxDcPwdet,
    TxGainPublication,
    FrequencySettle,
    /// Entire parameter executor, including critical entry/exit. All other
    /// operation intervals are children, not additive execution time.
    Tracking,
    /// The PHY grant-protect request (coexistence event 48 on timer 5) held
    /// around the RFPLL capacitor correction, from its set to its release.
    /// It is the interval the request is programmed, not a proof that the
    /// arbiter excluded every other radio from the air.
    GrantProtectRfpll,
    /// The grant-protect request held around the common branch (DCODE and
    /// RX gain calibration).
    GrantProtectCommon,
    /// The grant-protect request held around the transmit branch (TXDC/PWDET
    /// and the gain publication).
    GrantProtectTransmit,
    /// The Wi-Fi baseband held off by a calibration branch, from
    /// `DisableWifiBaseband` to `EnableMacBaseband`.
    WifiBasebandOff,
}

#[cfg(test)]
mod tests;
