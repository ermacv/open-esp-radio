//! What an access point asks a station of its power and of its channel, and the answers (IEEE Std 802.11-2024, 9.6.2.2 to
//! 9.6.2.5, 11.7.7, 11.8.7), and the channels that the station can use (9.4.2.16, 11.8.2.1).
//!
//! The station measures nothing: it owns no time and no hardware here. A Basic request is answered by a report that says
//! that the channel was not measured, for a station may not call itself incapable of that one (11.8.7); any other by that it
//! cannot.
//!
//! Received bytes reach this module; nothing here panics on them.

use core::num::NonZeroU8;

use oer_portable_values_bounded::Length;
use oer_portable_values_power::Dbm;

use crate::action::{ActionCategory, SpectrumManagementAction};
use crate::channel::{Band, Channel};
use crate::element::{ElementId, Elements};
use crate::phy::{LegacyRate, PhyRate, PpduBandwidth};
use crate::tsf::{TimestampField, TsfInstant};

/// The number that an answer repeats of its request. Zero is that of a report that nobody asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DialogToken(pub(crate) NonZeroU8);

/// What an access point asks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpectrumRequest<'a> {
    /// At what power the station sends, and how well it hears the request: a TPC Request.
    Power(DialogToken),
    /// Measurements.
    Measure(DialogToken, MeasurementRequests<'a>),
}

/// The Measurement Request elements of one frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MeasurementRequests<'a>(&'a [u8]);

impl<'a> SpectrumRequest<'a> {
    /// The request of an Action frame's `body`; `None` of any other action.
    pub fn parse(body: &'a [u8]) -> Option<Self> {
        let [category, action, token, elements @ ..] = body else {
            return None;
        };
        if ActionCategory::new(*category) != ActionCategory::SPECTRUM_MANAGEMENT {
            return None;
        }
        let token = DialogToken(NonZeroU8::new(*token)?);
        match SpectrumManagementAction::new(*action) {
            SpectrumManagementAction::TPC_REQUEST => Elements::new(elements)
                .any(|element| element.id == ElementId::TPC_REQUEST)
                .then_some(Self::Power(token)),
            SpectrumManagementAction::MEASUREMENT_REQUEST => {
                Some(Self::Measure(token, MeasurementRequests(elements)))
            }
            _ => None,
        }
    }
}

oer_portable_values_wire::octet_code! { "oer_protocols_ieee80211_wire::spectrum";
    /// A type of measurement: any octet, those of the spectrum's management named.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.19.1, Table 9-136.
    MeasurementType {
        BASIC = 0,
        CCA = 1,
        RPI_HISTOGRAM = 2,
    }
}

oer_portable_values_wire::bitfield! {
    /// The Measurement Request Mode field.
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.19.1, Figure 9-242.
    struct RequestMode[1] (little) {
        enable, with_enable: bool = 1..2;
    }
}

oer_portable_values_wire::bitfield! {
    /// The Measurement Report Mode field.
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.20.1, Figure 9-290.
    struct ReportMode[1] (little) {
        late, with_late: bool = 0..1;
        incapable, with_incapable: bool = 1..2;
    }
}

oer_portable_values_wire::bitfield! {
    /// The Map field of a Basic report.
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.20.2, Figure 9-292.
    struct BasicMap[1] (little) {
        unmeasured, with_unmeasured: bool = 4..5;
    }
}

/// The answer that one measurement is owed, of the two octets that it takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Finding {
    /// Nobody asked for it, or it was answered.
    None,
    /// The channel of this number was not measured: a Basic one.
    Unmeasured(u8),
    /// The time at which it was to begin has passed: a Basic one.
    Late,
    Incapable(Measurement),
}

/// The measurements of the spectrum's management (IEEE Std 802.11-2024, 9.4.2.19.1, Table 9-136).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Measurement {
    Basic,
    Cca,
    RpiHistogram,
}

/// How many measurements one frame can ask for: each has a number of its own that is not zero (9.4.2.19.1). So no frame is
/// long enough to ask for more.
const MEASUREMENTS: usize = u8::MAX as usize;
/// How many answers go in one frame; the others follow in the next ones (11.8.7).
const REPORTS_A_FRAME: usize = 14;

/// The answers that a station owes to the last Spectrum Measurement Request of its access point.
///
/// They lie in one place, whatever comes. A frame that comes while some are still owed takes the place of the one before, as it
/// does among radio measurements (11.10.6); 11.8.7 says nothing of it for these. The access point knows by the dialog's
/// number which of them was answered.
pub struct MeasurementReports {
    dialog: Option<DialogToken>,
    /// Each at its number less one.
    owed: [Finding; MEASUREMENTS],
}

/// What a frame of answers has: those up to this number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reported(u8);

impl MeasurementReports {
    /// Nothing is owed.
    pub const NONE: Self = Self {
        dialog: None,
        owed: [Finding::None; MEASUREMENTS],
    };

    /// Whether an answer is owed.
    pub const fn is_owed(&self) -> bool {
        self.dialog.is_some()
    }

    /// Nothing is owed any more.
    pub fn clear(&mut self) {
        self.dialog = None;
        self.owed.fill(Finding::None);
    }

    /// `requests` of the dialog `token` came at `now` of the network's time, where that is known, of a station that can use
    /// the channels that `can` says by their numbers.
    ///
    /// An answer is owed to each whole element that asks for a Basic, a CCA or an RPI histogram measurement. Other types do not
    /// go in this frame (9.4.2.19.1), and an element that turns requests or reports on or off has no answer (11.8.7): this
    /// station reports nothing that it was not asked.
    pub fn asked(
        &mut self,
        (token, requests): (DialogToken, MeasurementRequests<'_>),
        now: Option<TsfInstant>,
        can: impl Fn(u8) -> bool,
    ) {
        self.clear();
        for element in Elements::new(requests.0) {
            if element.id == ElementId::MEASUREMENT_REQUEST
                && let Some((number, finding)) = Finding::to(element.body, now, &can)
                && let Some(place) = self.owed.get_mut(usize::from(number.get().wrapping_sub(1)))
            {
                *place = finding;
                self.dialog = Some(token);
            }
        }
    }

    /// The body of the next frame of answers in `output`, and what it reports; `None`: nothing is owed. They are owed until
    /// [`Self::goes`].
    pub fn encode<'o>(
        &self,
        output: &'o mut [u8; MEASUREMENT_REPORTS_CAPACITY],
    ) -> Option<(&'o [u8], Reported)> {
        let dialog = self.dialog?;
        let mut writer = oer_portable_values_wire::Writer::new(output.as_mut_slice());
        let head = [
            ActionCategory::SPECTRUM_MANAGEMENT.value(),
            SpectrumManagementAction::MEASUREMENT_REPORT.value(),
            dialog.0.get(),
        ];
        writer.write(&head).ok()?;
        let mut written = head.len();
        let mut last = 0;
        let owed = (1..=u8::MAX)
            .zip(&self.owed)
            .filter_map(|(number, finding)| Some((number, finding.element(number)?)));
        for (number, (element, length)) in owed.take(REPORTS_A_FRAME) {
            let element = length.prefix(&element);
            writer.write(element).ok()?;
            written = written.saturating_add(element.len());
            last = number;
        }
        let body = Length::<MEASUREMENT_REPORTS_CAPACITY>::clamped(written).prefix(output);
        Some((body, Reported(last)))
    }

    /// The frame that reports `these` goes.
    pub fn goes(&mut self, Reported(last): Reported) {
        let went = self.owed.iter_mut().take(usize::from(last));
        went.for_each(|finding| *finding = Finding::None);
        if self.owed.iter().all(|finding| *finding == Finding::None) {
            self.dialog = None;
        }
    }
}

/// The longest element of one report: a Basic one.
const REPORT_CAPACITY: usize = 2 + 3 + 12;
/// The longest body of an answer to measurements.
pub const MEASUREMENT_REPORTS_CAPACITY: usize = 3 + REPORTS_A_FRAME * REPORT_CAPACITY;

impl Finding {
    /// The answer to the element's `body`, and its number; `None`: none is owed.
    fn to(
        body: &[u8],
        now: Option<TsfInstant>,
        can: impl Fn(u8) -> bool,
    ) -> Option<(NonZeroU8, Self)> {
        let &[
            number,
            mode,
            of,
            channel,
            s0,
            s1,
            s2,
            s3,
            s4,
            s5,
            s6,
            s7,
            _,
            _,
            ..,
        ] = body
        else {
            return None;
        };
        let number = NonZeroU8::new(number)?;
        if RequestMode::from_bytes([mode]).enable() {
            return None;
        }
        let of = match MeasurementType::new(of) {
            MeasurementType::BASIC => Measurement::Basic,
            MeasurementType::CCA => Measurement::Cca,
            MeasurementType::RPI_HISTOGRAM => Measurement::RpiHistogram,
            _ => return None,
        };
        let begins = TimestampField::from_bytes([s0, s1, s2, s3, s4, s5, s6, s7]).instant();
        let finding = match of {
            Measurement::Basic if can(channel) => {
                // Zero is at once.
                let late = begins.as_micros() != 0 && now.is_some_and(|now| begins < now);
                if late {
                    Self::Late
                } else {
                    Self::Unmeasured(channel)
                }
            }
            of => Self::Incapable(of),
        };
        Some((number, finding))
    }

    /// The element of the measurement `number`.
    fn element(self, number: u8) -> Option<([u8; REPORT_CAPACITY], Length<REPORT_CAPACITY>)> {
        let mode = ReportMode::from_bytes([0]);
        let (mode, of) = match self {
            Self::None => return None,
            Self::Unmeasured(_) => (mode, MeasurementType::BASIC),
            Self::Late => (mode.with_late(true), MeasurementType::BASIC),
            Self::Incapable(of) => (
                mode.with_incapable(true),
                match of {
                    Measurement::Basic => MeasurementType::BASIC,
                    Measurement::Cca => MeasurementType::CCA,
                    Measurement::RpiHistogram => MeasurementType::RPI_HISTOGRAM,
                },
            ),
        };
        let [mode] = mode.to_bytes();
        let [map] = BasicMap::from_bytes([0]).with_unmeasured(true).to_bytes();
        let id = ElementId::MEASUREMENT_REPORT.value();
        let of = of.value();
        Some(match self {
            // It began at no time and lasted none.
            Self::Unmeasured(channel) => (
                [
                    id, 15, number, mode, of, channel, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, map,
                ],
                Length::constant::<REPORT_CAPACITY>(),
            ),
            _ => (
                [id, 3, number, mode, of, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                Length::constant::<5>(),
            ),
        })
    }
}

const _: () = {
    if size_of::<Finding>() != 2 {
        panic!("an answer that is owed takes two octets");
    }
};

/// The weakest signal at which a receiver has to take a frame of `rate`, one spatial stream.
///
/// SOURCE: IEEE Std 802.11-2024, 15.4.6.2 and 16.3.8.2, which say it of 2 and of 11 Mb/s alone; Tables 17-21, 19-23 and
/// 27-58.
pub const fn least_signal(rate: PhyRate) -> Dbm {
    let (at_20_mhz, bandwidth) = match rate {
        PhyRate::Legacy(rate) => (
            match rate {
                LegacyRate::Dsss1M | LegacyRate::Dsss2M(_) => -80,
                LegacyRate::Cck5M5(_) | LegacyRate::Cck11M(_) => -76,
                LegacyRate::Ofdm6M => -82,
                LegacyRate::Ofdm9M => -81,
                LegacyRate::Ofdm12M => -79,
                LegacyRate::Ofdm18M => -77,
                LegacyRate::Ofdm24M => -74,
                LegacyRate::Ofdm36M => -70,
                LegacyRate::Ofdm48M => -66,
                LegacyRate::Ofdm54M => -65,
            },
            PpduBandwidth::Mhz20,
        ),
        // The MCSs of each further stream repeat the first one's.
        PhyRate::Ht(rate) => (of_mcs(rate.mcs().index() % 8), rate.bandwidth()),
        PhyRate::He(rate) => (of_mcs(rate.mcs().index()), rate.bandwidth()),
    };
    Dbm::new(match bandwidth {
        PpduBandwidth::Mhz20 => at_20_mhz,
        _ => at_20_mhz.saturating_add(3),
    })
}

const fn of_mcs(mcs: u8) -> i8 {
    match mcs {
        0 => -82,
        1 => -79,
        2 => -77,
        3 => -74,
        4 => -70,
        5 => -66,
        6 => -65,
        7 => -64,
        8 => -59,
        9 => -57,
        10 => -54,
        _ => -52,
    }
}

/// How far a received frame lay above the weakest that its rate asks for, in dB, as a signed octet holds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LinkMargin(i8);

impl LinkMargin {
    /// Of a frame whose signal or rate the receiver did not say: none.
    pub const UNKNOWN: Self = Self(0);

    /// Of a frame that came at `signal`, where its rate asks for `least`.
    pub const fn of(signal: Dbm, least: Dbm) -> Self {
        Self(signal.get().saturating_sub(least.get()))
    }
}

/// The body of an answer to a TPC Request.
pub const TPC_REPORT_BODY_LEN: usize = 7;

/// The answer to the TPC Request of the dialog `token`: the station radiates `power` with the answer, and the request lay
/// `margin` above what its rate asks for.
pub const fn tpc_report(
    token: DialogToken,
    power: Dbm,
    margin: LinkMargin,
) -> [u8; TPC_REPORT_BODY_LEN] {
    [
        ActionCategory::SPECTRUM_MANAGEMENT.value(),
        SpectrumManagementAction::TPC_REPORT.value(),
        token.0.get(),
        ElementId::TPC_REPORT.value(),
        2,
        power.get().cast_unsigned(),
        margin.0.cast_unsigned(),
    ]
}

/// The most groups of channels there are: every other one of the 14 at 2.4 GHz and of the 28 at 5 GHz.
const GROUPS: usize = 7 + 14;

/// The channels that a station can use, as its Supported Channels element says them: each group's first and how many follow
/// one another, one number apart at 2.4 GHz and four at 5.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SupportedChannels {
    element: [u8; Self::CAPACITY],
    length: Length<{ Self::CAPACITY }>,
}

impl SupportedChannels {
    /// The element's octets with every group in it.
    pub(crate) const CAPACITY: usize = 2 + 2 * GROUPS;

    /// The primaries of `channels`, whatever their order.
    pub fn new(channels: impl Iterator<Item = Channel> + Clone) -> Self {
        let has = |band, number| {
            channels
                .clone()
                .any(|channel| channel.band() == band && channel.number() == number)
        };
        let mut element = [0; Self::CAPACITY];
        let [id, length, tuples @ ..] = &mut element;
        *id = ElementId::SUPPORTED_CHANNELS.value();
        let mut free = oer_portable_values_wire::Writer::new(tuples);
        let mut octets: u8 = 0;
        for (band, step) in [(Band::Ghz2_4, 1_u8), (Band::Ghz5, 4)] {
            for first in 1..=LAST_CHANNEL {
                let follows = first
                    .checked_sub(step)
                    .is_some_and(|before| has(band, before));
                if follows || !has(band, first) {
                    continue;
                }
                let more = (1..).map_while(|place: u8| {
                    let number = place.checked_mul(step)?.checked_add(first)?;
                    has(band, number).then_some(())
                });
                let count = more.fold(1_u8, |count, ()| count.saturating_add(1));
                if free.write(&[first, count]).is_ok() {
                    octets = octets.saturating_add(2);
                }
            }
        }
        *length = octets;
        Self {
            element,
            length: Length::clamped(usize::from(octets).saturating_add(2)),
        }
    }

    /// The element.
    pub(crate) fn as_bytes(&self) -> &[u8] {
        self.length.prefix(&self.element)
    }
}

/// The highest number of a channel at 5 GHz.
const LAST_CHANNEL: u8 = 177;

#[cfg(test)]
mod tests;
