//! Station-owned BSS observations and candidate selection.

use core::mem::MaybeUninit;

use oer_portable_memory_placement::Occupied;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_wire::channel::Channel;
use oer_protocols_ieee80211_wire::power::Dbm;
use oer_protocols_ieee80211_wire::scan::{ElementList, ScanFrame, ScanRecord};

/// What a scan table did with one frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanObservation {
    /// It is no beacon or probe response of a BSS on a channel, or of none that the scan is for.
    Ignored,
    /// A new BSS took a free record, behind the others.
    Inserted,
    /// A known BSS's record changed.
    Updated,
    /// A known BSS's record stayed as it was.
    Duplicate,
    /// A new BSS found the table full: the result misses at least that one.
    Dropped,
}

/// One BSS observation: the decoded beacon or probe response and its signal
/// level.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BssObservation {
    pub record: ScanRecord,
    /// The primary channel the station takes the BSS to be on: the DS Parameter
    /// Set's, or the receiver's when the frame carries none.
    pub channel: Channel,
    /// The ERP protection the frame's ERP elements ask for
    /// ([`crate::association::erp_protection`]).
    pub erp: oer_protocols_ieee80211_wire::protection::ErpProtection,
    /// The received signal level, `None` when the receiver reported
    /// none; an unknown level ranks below every known one.
    pub rssi: Option<Dbm>,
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
}

impl<'r, const N: usize> ScanTable<'r, N> {
    /// The empty table, its cells made in `room`, one after another.
    pub fn new(room: &'r mut ScanRoom<N>) -> Self {
        Self {
            cells: room.cells.each_mut().map(|cell| Occupied::fill(cell, None)),
            free: Occupied::fill(&mut room.free, None),
            length: Length::ZERO,
        }
    }

    pub fn clear(&mut self) {
        for cell in &mut self.cells {
            **cell = None;
        }
        self.length = Length::ZERO;
    }

    /// Present observations in insertion order.
    pub fn records(&self) -> impl Iterator<Item = &ScanRecord> + Clone {
        self.observations().map(|observation| &observation.record)
    }

    /// Present observations, in insertion order.
    pub fn observations(&self) -> impl Iterator<Item = &BssObservation> + Clone {
        self.cells
            .iter()
            .take(self.length.get())
            .filter_map(|cell| cell.as_ref())
    }

    /// Parse and merge one beacon/probe response by BSSID, received on
    /// `receive_channel`.
    pub fn observe_management(
        &mut self,
        frame: &[u8],
        receive_channel: Channel,
        rssi: Option<Dbm>,
    ) -> ScanObservation {
        self.observe(frame, receive_channel, rssi, |_| true)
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
        receive_channel: Channel,
        rssi: Option<Dbm>,
        ssid: &[u8],
    ) -> ScanObservation {
        self.observe(frame, receive_channel, rssi, |record| {
            record.ssid_bytes() == ssid
        })
    }

    fn observe(
        &mut self,
        frame: &[u8],
        receive_channel: Channel,
        rssi: Option<Dbm>,
        admit: impl FnOnce(&ScanRecord) -> bool,
    ) -> ScanObservation {
        let Some(frame) = ScanFrame::parse(frame) else {
            return ScanObservation::Ignored;
        };
        let heard = self.free.insert(BssObservation {
            record: ScanRecord::new(frame.bssid(), frame.beacon_interval()),
            channel: receive_channel.primary(),
            erp: crate::association::erp_protection(frame.erp_elements()),
            rssi,
        });
        frame.decode(&mut heard.record, receive_channel.band());
        // A frame without a DS Parameter Set names no channel: the BSS is
        // taken to be where the frame was heard. One that names no channel of the band is nowhere.
        match heard.record.ds_channel {
            None => {}
            Some(Ok(channel)) => heard.channel = channel,
            Some(Err(_)) => return ScanObservation::Ignored,
        }

        for cell in self.cells.iter_mut().take(self.length.get()) {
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
                    return ScanObservation::Duplicate;
                }
                let BssObservation { rssi, erp, .. } = known;
                (*rssi, *erp) = (heard.rssi, heard.erp);
                return ScanObservation::Updated;
            }
            if known == heard {
                return ScanObservation::Duplicate;
            }
            core::mem::swap(cell, &mut self.free);
            return ScanObservation::Updated;
        }

        if !admit(&heard.record) {
            return ScanObservation::Ignored;
        }
        let Some(vacant) = self.cells.get_mut(self.length.get()) else {
            return ScanObservation::Dropped;
        };
        core::mem::swap(vacant, &mut self.free);
        self.length = self.length.increment();
        ScanObservation::Inserted
    }
}

#[cfg(test)]
pub(crate) mod tests;
