//! Station-owned BSS observations and candidate selection.

use core::mem::MaybeUninit;

use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_wire::scan::{ElementList, ScanFrame, ScanRecord};

/// The scan result: its records and whether it holds every BSS heard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScanSummary {
    pub records: usize,
    pub completeness: ScanCompleteness,
}

/// Whether a scan table holds every BSS it heard since it was cleared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanCompleteness {
    /// Every BSS heard has its record.
    Complete,
    /// The table was full when a new BSS was heard: the result misses at
    /// least that one.
    Truncated,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanObservation {
    Ignored,
    Inserted { index: usize },
    Updated { index: usize },
    Duplicate { index: usize },
    Dropped,
}

/// One BSS observation: the decoded beacon or probe response, the signal
/// level and the time the receiver took it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BssObservation {
    pub record: ScanRecord,
    /// The channel the station takes the BSS to be on: the DS Parameter
    /// Set's channel, or the receiver's when the frame carries none.
    pub channel: u8,
    /// The ERP protection the frame's ERP elements ask for
    /// ([`crate::association::erp_protection`]).
    pub erp: oer_protocols_ieee80211_wire::protection::ErpProtection,
    /// The received signal level in dBm, `None` when the receiver reported
    /// none; an unknown level ranks below every known one.
    pub rssi: Option<i8>,
    /// The receiver's monotonic time of this frame's reception, from its
    /// receive timestamp; a station advances the record's `timestamp` by the
    /// time since to set its own TSF. `None` when the receiver had no
    /// reception time for the frame.
    pub received_at: Option<Instant>,
}

/// The place of a [`ScanTable`]'s cells.
pub struct ScanRoom<const N: usize> {
    cells: [MaybeUninit<Cell>; N],
    free: MaybeUninit<Cell>,
}

impl<const N: usize> ScanRoom<N> {
    /// The room with nothing in it.
    pub const EMPTY: Self = Self {
        cells: [const { MaybeUninit::uninit() }; N],
        free: MaybeUninit::uninit(),
    };
}

/// What a cell holds: a network that was heard, or none.
type Cell = Option<BssObservation>;

/// The networks a station heard, at most `N`, in the order it heard them first.
///
/// A frame is decoded in the free cell, where its network stays: the cell takes the position of
/// the network, and what lay there is the free one. So no record is copied.
pub struct ScanTable<'r, const N: usize> {
    /// Each cell lies where it was made, and its handle at the position of its network.
    cells: [Occupied<'r, Cell>; N],
    free: Occupied<'r, Cell>,
    length: Length<N>,
    completeness: ScanCompleteness,
}

impl<'r, const N: usize> ScanTable<'r, N> {
    /// The empty table, its cells made in `room`, one after another.
    pub fn new(room: &'r mut ScanRoom<N>) -> Self {
        Self {
            cells: room.cells.each_mut().map(|cell| Occupied::fill(cell, None)),
            free: Occupied::fill(&mut room.free, None),
            length: Length::ZERO,
            completeness: ScanCompleteness::Complete,
        }
    }

    pub fn clear(&mut self) {
        for cell in &mut self.cells {
            **cell = None;
        }
        self.length = Length::ZERO;
        self.completeness = ScanCompleteness::Complete;
    }

    /// Present observations in insertion order.
    pub fn records(&self) -> impl Iterator<Item = &ScanRecord> + Clone {
        self.observations().map(|observation| &observation.record)
    }

    /// Present observations with their reception times, in insertion order.
    pub fn observations(&self) -> impl Iterator<Item = &BssObservation> + Clone {
        self.cells
            .iter()
            .take(self.length.get())
            .filter_map(|cell| cell.as_ref())
    }

    /// The observation at `index`, as a [`ScanObservation`] names it;
    /// `None` for an index past those that are present.
    pub fn get(&self, index: usize) -> Option<&ScanRecord> {
        self.records().nth(index)
    }

    pub fn summary(&self) -> ScanSummary {
        ScanSummary {
            records: self.length.get(),
            completeness: self.completeness,
        }
    }

    /// Parse and merge one beacon/probe response by BSSID, received on
    /// `receive_channel` at `received_at` on the receiver's monotonic clock,
    /// when known.
    pub fn observe_management(
        &mut self,
        frame: &[u8],
        receive_channel: u8,
        rssi: Option<i8>,
        received_at: Option<Instant>,
    ) -> ScanObservation {
        self.observe(frame, receive_channel, rssi, received_at, |_| true)
    }

    /// As [`Self::observe_management`], but a BSS the table does not hold
    /// yet enters it only when it names `ssid`: a connect's scan keeps its
    /// capacity for its own network wherever other networks crowd the air.
    /// A held BSS is still updated by any of its frames, so a hidden
    /// network's empty-SSID beacon refreshes the record its probe response
    /// made.
    pub fn observe_network(
        &mut self,
        frame: &[u8],
        receive_channel: u8,
        rssi: Option<i8>,
        received_at: Option<Instant>,
        ssid: &[u8],
    ) -> ScanObservation {
        self.observe(frame, receive_channel, rssi, received_at, |record| {
            record.ssid_bytes() == ssid
        })
    }

    fn observe(
        &mut self,
        frame: &[u8],
        receive_channel: u8,
        rssi: Option<i8>,
        received_at: Option<Instant>,
        admit: impl FnOnce(&ScanRecord) -> bool,
    ) -> ScanObservation {
        let Some(frame) = ScanFrame::parse(frame) else {
            return ScanObservation::Ignored;
        };
        let heard = self.free.insert(BssObservation {
            record: ScanRecord::new(frame.bssid()),
            channel: receive_channel,
            erp: crate::association::erp_protection(frame.erp_elements()),
            rssi,
            received_at,
        });
        frame.decode(&mut heard.record);
        // A frame without a DS Parameter Set names no channel: the BSS is
        // taken to be where the frame was heard.
        if let Some(channel) = heard.record.ds_channel {
            heard.channel = channel;
        }

        for (index, cell) in self.cells.iter_mut().take(self.length.get()).enumerate() {
            let Some(known) = cell.as_mut() else {
                continue;
            };
            if known.record.bssid != heard.record.bssid {
                continue;
            }
            // A BSS record is current control-plane state, not a sample
            // selected by peak RSSI. HT/ERP protection, WMM and Operation
            // elements can change while a BSSID remains the same. Keeping
            // the strongest historical frame would retain stale policy
            // indefinitely whenever a later beacon happened to be even
            // one dB weaker.
            //
            // A hidden-SSID beacon is the one exception to wholesale
            // replacement: preserve an SSID learned from a probe response
            // while still taking every current advertised parameter from
            // the latest complete frame.
            if heard.record.ssid_bytes().is_empty() && !known.record.ssid_bytes().is_empty() {
                heard.record.copy_ssid_from(&known.record);
            }
            if heard.record.information_elements == ElementList::Truncated
                && known.record.information_elements == ElementList::Complete
            {
                // A malformed suffix cannot prove that a previously
                // observed security/protection element disappeared. Keep
                // the complete record, but retain the current signal
                // sample used to select among BSSIDs and this frame's
                // ERP decision: either its ERP elements were checked
                // whole, or their damage asks for protection. The next
                // complete frame sets it anew.
                if known.rssi == heard.rssi && known.erp == heard.erp {
                    return ScanObservation::Duplicate { index };
                }
                let BssObservation { rssi, erp, .. } = known;
                (*rssi, *erp) = (heard.rssi, heard.erp);
                return ScanObservation::Updated { index };
            }
            if known == heard {
                return ScanObservation::Duplicate { index };
            }
            core::mem::swap(cell, &mut self.free);
            return ScanObservation::Updated { index };
        }

        if !admit(&heard.record) {
            return ScanObservation::Ignored;
        }
        let index = self.length.get();
        let Some(vacant) = self.cells.get_mut(index) else {
            self.completeness = ScanCompleteness::Truncated;
            return ScanObservation::Dropped;
        };
        core::mem::swap(vacant, &mut self.free);
        self.length = self.length.increment();
        ScanObservation::Inserted { index }
    }
}

/// Select the strongest complete observation with an exact SSID match.
pub fn best_matching_ssid<'a>(
    observations: impl IntoIterator<Item = &'a BssObservation>,
    ssid: &[u8],
) -> Option<&'a BssObservation> {
    observations
        .into_iter()
        .filter(|observation| {
            observation.record.ssid_bytes() == ssid && (1..=13).contains(&observation.channel)
        })
        .max_by_key(|observation| observation.rssi)
}

/// Select the strongest exact SSID match that admits the station's security
/// policy.
pub fn best_matching_ssid_and_security<'a>(
    observations: impl IntoIterator<Item = &'a BssObservation>,
    ssid: &[u8],
    policy: crate::security::StaSecurityPolicy,
) -> Option<&'a BssObservation> {
    observations
        .into_iter()
        .filter(|observation| {
            let record = &observation.record;
            record.ssid_bytes() == ssid
                && (1..=13).contains(&observation.channel)
                && crate::security::select_association_rsn(record, policy).is_ok()
        })
        .max_by_key(|observation| observation.rssi)
}

#[cfg(test)]
pub(crate) mod tests;
