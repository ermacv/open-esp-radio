//! Allocation-free IEEE 802.11 Fine Timing Measurement Action codecs.
//!
//! The field order and assigned values in this module follow IEEE Std
//! 802.11-2024, 9.4.2.166 and 9.6.7.1/32/33. This codec deliberately stops at
//! the Action body. A MAC owner remains responsible for the management header,
//! sequence control, FCS, protection policy and physical publication.
//!
//! A reserved field is read over, whatever it holds (9.2.2), and so is what lies
//! behind the fields that an element has here: its subelements (9.4.2.166).
//! What a peer says stays as it said it; what of it can be used its reader
//! decides.
//!
//! Received bytes reach this module; nothing here panics on them.

use core::marker::PhantomData;
use core::num::NonZeroU8;

use oer_portable_time_values::DomainDuration;
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::bits::{U8, U64};

use crate::action::{ActionCategory, PublicAction};
use crate::element::ElementId;
use crate::tsf::{TimeUnits, TsfInstant};

pub const FTM_PARAMETERS_FIELD_LEN: usize = 9;
pub const FTM_PARAMETERS_ELEMENT_LEN: usize = 2 + FTM_PARAMETERS_FIELD_LEN;
pub const FTM_REQUEST_PREFIX_LEN: usize = 3;
pub const FTM_INITIAL_REQUEST_BODY_LEN: usize = FTM_REQUEST_PREFIX_LEN + FTM_PARAMETERS_ELEMENT_LEN;
pub const FTM_MEASUREMENT_PREFIX_LEN: usize = 20;

/// Why an FTM Parameters element says nothing that can be read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmParameterError {
    WrongElementId,
    /// Shorter than its fields.
    WrongElementLength,
    /// An answer of the reserved Status Indication 0.
    ReservedStatus,
    InvalidBurstDuration,
    InvalidFormatAndBandwidth,
    /// An answer that grants a session leaves out how long a burst lasts, how many frames it has or
    /// its format: the codes of "no preference", which only a request has.
    ResponseNoPreference,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmWireError {
    BodyTooShort,
    WrongCategory,
    WrongPublicAction,
    ReservedTrigger,
    MalformedInformationElement,
    DuplicateParametersElement,
    Parameters(FtmParameterError),
}

impl From<FtmParameterError> for FtmWireError {
    fn from(error: FtmParameterError) -> Self {
        Self::Parameters(error)
    }
}

crate::closed_code::closed_code! {
    /// The Trigger field of an FTM Request (IEEE Std 802.11-2024, 9.6.7.32).
    pub enum FtmTrigger: 8, FtmWireError::ReservedTrigger => FtmWireError {
        Stop = 0,
        StartOrContinue = 1,
    }
}

crate::closed_code::closed_code! {
    /// The Burst Duration field (IEEE Std 802.11-2024, 9.4.2.166, Table
    /// 9-322). Its code of no preference is no duration.
    pub enum FtmBurstDuration: 4, FtmParameterError::InvalidBurstDuration => FtmParameterError {
        Micros250 = 2,
        Micros500 = 3,
        Millis1 = 4,
        Millis2 = 5,
        Millis4 = 6,
        Millis8 = 7,
        Millis16 = 8,
        Millis32 = 9,
        Millis64 = 10,
        Millis128 = 11,
    }
}

impl FtmBurstDuration {
    /// The code of a request that prefers none.
    const NO_PREFERENCE: U8<4> = U8::ONES;

    /// The span of the domain `D`.
    pub const fn span<D>(self) -> DomainDuration<D> {
        DomainDuration::from_micros(match self {
            Self::Micros250 => 250,
            Self::Micros500 => 500,
            Self::Millis1 => 1_000,
            Self::Millis2 => 2_000,
            Self::Millis4 => 4_000,
            Self::Millis8 => 8_000,
            Self::Millis16 => 16_000,
            Self::Millis32 => 32_000,
            Self::Millis64 => 64_000,
            Self::Millis128 => 128_000,
        })
    }
}

crate::closed_code::closed_code! {
    /// The Format And Bandwidth field (IEEE Std 802.11-2024, 9.4.2.166,
    /// Table 9-325). Its code of no preference is no format.
    pub enum FtmFormatAndBandwidth: 6, FtmParameterError::InvalidFormatAndBandwidth => FtmParameterError {
        NonHt5Mhz = 4,
        NonHt10Mhz = 6,
        NonHt20Mhz = 8,
        HtMixed20Mhz = 9,
        Vht20Mhz = 10,
        HtMixed40Mhz = 11,
        Vht40Mhz = 12,
        Vht80Mhz = 13,
        Vht80Plus80Mhz = 14,
        Vht160MhzSeparateLos = 15,
        Vht160MhzSingleLo = 16,
        Dmg2160Mhz = 31,
    }
}

/// How many burst instances a request asks for: two to this power, of 0 to 14 (IEEE Std 802.11-2024,
/// 9.4.2.166). The 15 of a request is no preference.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequestedBursts(Index<15>);

impl RequestedBursts {
    /// One burst.
    pub const SINGLE: Self = Self(Index::FIRST);

    /// Two to the power of `exponent`.
    pub const fn new(exponent: Index<15>) -> Self {
        Self(exponent)
    }

    /// Whether it is one burst.
    pub const fn is_single(self) -> bool {
        self.0.get() == 0
    }

    const fn of_field(field: U8<4>) -> Option<Self> {
        match Index::new(field.get() as usize) {
            Ok(exponent) => Some(Self(exponent)),
            Err(_) => None,
        }
    }

    const fn field(of: Option<Self>) -> U8<4> {
        match of {
            // Below 15, by its type.
            Some(Self(exponent)) => U8::field::<0>(exponent.to_u8()),
            None => U8::ONES,
        }
    }
}

/// How many burst instances a session was given: two to this power, of 0 to 15 (IEEE Std 802.11-2024,
/// 9.4.2.166).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BurstsExponent(U8<4>);

impl BurstsExponent {
    /// One burst.
    pub const SINGLE: Self = Self(U8::ZERO);

    /// Two to the power of `exponent`.
    pub const fn new(exponent: U8<4>) -> Self {
        Self(exponent)
    }

    /// The exponent.
    pub const fn get(self) -> U8<4> {
        self.0
    }

    /// Whether it is one burst.
    pub const fn is_single(self) -> bool {
        self.0.get() == 0
    }
}

/// How many FTM frames a burst has: 1 to 31 (IEEE Std 802.11-2024, 9.4.2.166). Zero is a request's no
/// preference.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct FtmsPerBurst(NonZeroU8);

impl FtmsPerBurst {
    /// `frames` a burst; `None` of zero.
    pub const fn new(frames: U8<5>) -> Option<Self> {
        match NonZeroU8::new(frames.get()) {
            Some(frames) => Some(Self(frames)),
            None => None,
        }
    }

    /// `FRAMES` a burst; what is not 1 to 31 does not build.
    ///
    /// ```compile_fail,E0080
    /// # use oer_protocols_ieee80211_wire::ftm::FtmsPerBurst;
    /// let _ = FtmsPerBurst::constant::<0>();
    /// ```
    pub const fn constant<const FRAMES: u8>() -> Self {
        const {
            match Self::new(U8::constant::<FRAMES>()) {
                Some(frames) => frames,
                None => panic!("a burst has a frame"),
            }
        }
    }

    /// The frames.
    pub const fn get(self) -> u8 {
        self.0.get()
    }

    /// The whole exchanges of a burst at the most: each frame but the last has its times in the
    /// next.
    pub const fn exchanges(self) -> u8 {
        self.0.get().saturating_sub(1)
    }

    const fn field(self) -> U8<5> {
        // 1 to 31, by its constructor.
        U8::field::<0>(self.0.get())
    }
}

/// The Min Delta FTM field: the shortest time between two FTM frames of a
/// burst, in units of 100 µs (IEEE Std 802.11-2024, 9.4.2.166). Its zero names no time: a request
/// prefers none, and an answer has not said it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MinDeltaFtm(NonZeroU8);

impl MinDeltaFtm {
    /// `units` of 100 µs.
    pub const fn new(units: NonZeroU8) -> Self {
        Self(units)
    }

    /// The span of the domain `D`: at most 25.5 ms.
    pub const fn span<D>(self) -> DomainDuration<D> {
        DomainDuration::from_micros((self.0.get() as u64).wrapping_mul(100))
    }

    const fn of_field(units: u8) -> Option<Self> {
        match NonZeroU8::new(units) {
            Some(units) => Some(Self(units)),
            None => None,
        }
    }

    const fn field(of: Option<Self>) -> u8 {
        match of {
            Some(Self(units)) => units.get(),
            None => 0,
        }
    }
}

/// The Burst Period field: the time between two bursts, in units of 100 ms (IEEE Std 802.11-2024,
/// 9.4.2.166). It is reserved with a single burst.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct BurstPeriod(u16);

impl BurstPeriod {
    /// No period: a single burst, or no preference.
    pub const NONE: Self = Self(0);

    /// `units` of 100 ms.
    pub const fn new(units: u16) -> Self {
        Self(units)
    }

    /// The count of 100 ms units.
    pub const fn units(self) -> u16 {
        self.0
    }

    /// The span of the domain `D`: at most about 109 minutes.
    pub const fn span<D>(self) -> DomainDuration<D> {
        DomainDuration::from_micros((self.0 as u64).wrapping_mul(100_000))
    }
}

/// The Value field of a failed answer: how long to wait before a new
/// request, 0 to 31 s (IEEE Std 802.11-2024, 9.4.2.166, Status Indication
/// 3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RetryAfter(U8<5>);

impl RetryAfter {
    /// `seconds` seconds.
    pub const fn new(seconds: U8<5>) -> Self {
        Self(seconds)
    }

    /// The span of the domain `D`.
    pub const fn span<D>(self) -> DomainDuration<D> {
        DomainDuration::from_secs(self.0.get() as u32)
    }
}

/// The Partial TSF Timer field: bits 25 to 10 of the answering station's TSF at the start of the
/// first burst (IEEE Std 802.11-2024, 9.4.2.166), so an instant in time units that comes again after
/// 65 536 of them. Any value of it is one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PartialTsf(u16);

impl PartialTsf {
    /// The farthest that a sender names ahead of the TSF.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.166 with Figure 9-724: the difference to the TSF, modulo
    /// 65 536, is from 0 to 63 487 of a time to come. What is left of the circle is of a time that
    /// passed, and of a gap between the two.
    pub const FARTHEST: TimeUnits = TimeUnits::new(63_487);

    /// The field as it was received.
    pub const fn from_field(field: u16) -> Self {
        Self(field)
    }

    /// The time `ahead` of `now`, for a frame that we send. `None`: it is farther than
    /// [`Self::FARTHEST`], and its receiver would take it for one that passed.
    pub const fn ahead_of(now: TsfInstant, ahead: TimeUnits) -> Option<Self> {
        if ahead.get() > Self::FARTHEST.get() {
            return None;
        }
        Some(Self(Self::of(now).0.wrapping_add(ahead.get())))
    }

    /// Those bits of `at`.
    pub const fn of(at: TsfInstant) -> Self {
        // Sixteen bits are left, so the conversion drops none.
        Self(((at.as_micros() >> 10) & 0xffff) as u16)
    }
}

/// What an initial FTM Request asks for. `None` of a field is no preference.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FtmRequestParameters {
    pub bursts: Option<RequestedBursts>,
    pub burst_duration: Option<FtmBurstDuration>,
    pub min_delta: Option<MinDeltaFtm>,
    pub first_burst: Option<PartialTsf>,
    pub asap: FtmAsap,
    pub ftms_per_burst: Option<FtmsPerBurst>,
    pub format_and_bandwidth: Option<FtmFormatAndBandwidth>,
    /// Reserved, and sent as zero, with a single burst.
    pub burst_period: BurstPeriod,
}

impl FtmRequestParameters {
    /// The FTM Parameters element.
    pub const fn encode_element(self) -> [u8; FTM_PARAMETERS_ELEMENT_LEN] {
        // Of a request the Status Indication and its Value are reserved (9.4.2.166).
        let single = matches!(self.bursts, Some(bursts) if bursts.is_single());
        let fields = FtmParameterFields::from_bytes([0; 9])
            .with_bursts(RequestedBursts::field(self.bursts))
            .with_duration(match self.burst_duration {
                Some(duration) => duration.wire(),
                None => FtmBurstDuration::NO_PREFERENCE,
            })
            .with_partial_tsf(match self.first_burst {
                Some(PartialTsf(field)) => field,
                None => 0,
            })
            .with_no_partial_tsf(self.first_burst.is_none())
            .with_asap(self.asap.bit())
            .with_ftms(match self.ftms_per_burst {
                Some(frames) => frames.field(),
                None => U8::ZERO,
            })
            .with_bandwidth(match self.format_and_bandwidth {
                Some(format) => format.wire(),
                None => U8::ZERO,
            })
            .with_burst_period(if single { 0 } else { self.burst_period.units() })
            .with_min_delta(MinDeltaFtm::field(self.min_delta));
        parameters_element(fields)
    }

    /// Read the FTM Parameters element of a request.
    ///
    /// # Errors
    ///
    /// Why it cannot be read.
    pub fn decode_element(element: &[u8]) -> Result<Self, FtmParameterError> {
        let fields = parameter_fields(element)?;
        Ok(Self {
            bursts: RequestedBursts::of_field(fields.bursts()),
            burst_duration: burst_duration(fields)?,
            min_delta: MinDeltaFtm::of_field(fields.min_delta()),
            first_burst: (!fields.no_partial_tsf())
                .then(|| PartialTsf::from_field(fields.partial_tsf())),
            asap: FtmAsap::of(fields),
            ftms_per_burst: FtmsPerBurst::new(fields.ftms()),
            format_and_bandwidth: format_and_bandwidth(fields)?,
            burst_period: burst_period(fields),
        })
    }
}

/// The ASAP Capable subfield: whether the answering station can start a burst
/// as soon as possible (IEEE Std 802.11-2024, 9.4.2.166).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmAsapCapability {
    Capable,
    Incapable,
}

/// The ASAP subfield: whether the first burst starts as soon as possible or
/// at the partial TSF timer (IEEE Std 802.11-2024, 9.4.2.166).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmAsap {
    AsSoonAsPossible,
    AtPartialTsf,
}

impl FtmAsap {
    const fn of(fields: FtmParameterFields) -> Self {
        if fields.asap() {
            Self::AsSoonAsPossible
        } else {
            Self::AtPartialTsf
        }
    }

    const fn bit(self) -> bool {
        matches!(self, Self::AsSoonAsPossible)
    }
}

/// What an answering station gives a session, in the initial FTM frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FtmAllocation {
    pub bursts: BurstsExponent,
    pub burst_duration: FtmBurstDuration,
    /// `None`: it did not name one, though it is to.
    pub min_delta: Option<MinDeltaFtm>,
    pub first_burst: PartialTsf,
    pub asap_capable: FtmAsapCapability,
    pub asap: FtmAsap,
    pub ftms_per_burst: FtmsPerBurst,
    pub format_and_bandwidth: FtmFormatAndBandwidth,
    /// Reserved with a single burst, and read as none.
    pub burst_period: BurstPeriod,
}

/// The answer to an initial FTM Request (IEEE Std 802.11-2024, 9.4.2.166, Table 9-321). One that
/// refuses says nothing else.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmResponse {
    Granted(FtmAllocation),
    /// The same request is not to be sent again.
    Incapable,
    /// No request is to be sent for so long.
    Failed(RetryAfter),
}

impl FtmResponse {
    /// Read the FTM Parameters element of an answer.
    ///
    /// # Errors
    ///
    /// Why it cannot be read.
    pub fn decode_element(element: &[u8]) -> Result<Self, FtmParameterError> {
        let fields = parameter_fields(element)?;
        match fields.status() {
            FtmStatusIndication::Reserved => return Err(FtmParameterError::ReservedStatus),
            FtmStatusIndication::Incapable => return Ok(Self::Incapable),
            FtmStatusIndication::Failed => {
                return Ok(Self::Failed(RetryAfter::new(fields.retry())));
            }
            FtmStatusIndication::Successful => {}
        }
        let (Some(burst_duration), Some(ftms_per_burst), Some(format_and_bandwidth)) = (
            burst_duration(fields)?,
            FtmsPerBurst::new(fields.ftms()),
            format_and_bandwidth(fields)?,
        ) else {
            return Err(FtmParameterError::ResponseNoPreference);
        };
        Ok(Self::Granted(FtmAllocation {
            bursts: BurstsExponent::new(fields.bursts()),
            burst_duration,
            min_delta: MinDeltaFtm::of_field(fields.min_delta()),
            first_burst: PartialTsf::from_field(fields.partial_tsf()),
            asap_capable: if fields.asap_capable() {
                FtmAsapCapability::Capable
            } else {
                FtmAsapCapability::Incapable
            },
            asap: FtmAsap::of(fields),
            ftms_per_burst,
            format_and_bandwidth,
            burst_period: burst_period(fields),
        }))
    }

    /// The FTM Parameters element.
    pub const fn encode_element(self) -> [u8; FTM_PARAMETERS_ELEMENT_LEN] {
        let none = FtmParameterFields::from_bytes([0; 9]);
        parameters_element(match self {
            Self::Incapable => none.with_status(FtmStatusIndication::Incapable),
            Self::Failed(RetryAfter(seconds)) => none
                .with_status(FtmStatusIndication::Failed)
                .with_retry(seconds),
            Self::Granted(allocation) => none
                .with_status(FtmStatusIndication::Successful)
                .with_bursts(allocation.bursts.get())
                .with_duration(allocation.burst_duration.wire())
                .with_min_delta(MinDeltaFtm::field(allocation.min_delta))
                .with_partial_tsf(allocation.first_burst.0)
                .with_asap_capable(matches!(
                    allocation.asap_capable,
                    FtmAsapCapability::Capable
                ))
                .with_asap(allocation.asap.bit())
                .with_ftms(allocation.ftms_per_burst.field())
                .with_bandwidth(allocation.format_and_bandwidth.wire())
                .with_burst_period(if allocation.bursts.is_single() {
                    0
                } else {
                    allocation.burst_period.units()
                }),
        })
    }
}

/// The fields of an FTM Parameters element; subelements may follow them.
fn parameter_fields(element: &[u8]) -> Result<FtmParameterFields, FtmParameterError> {
    let [id, length, body @ ..] = element else {
        return Err(FtmParameterError::WrongElementLength);
    };
    if ElementId::new(*id) != ElementId::FTM_PARAMETERS {
        return Err(FtmParameterError::WrongElementId);
    }
    if usize::from(*length) != body.len() {
        return Err(FtmParameterError::WrongElementLength);
    }
    body.first_chunk::<FTM_PARAMETERS_FIELD_LEN>()
        .map(|fields| FtmParameterFields::from_bytes(*fields))
        .ok_or(FtmParameterError::WrongElementLength)
}

/// The burst's duration; `None` of the code of no preference.
fn burst_duration(
    fields: FtmParameterFields,
) -> Result<Option<FtmBurstDuration>, FtmParameterError> {
    if fields.duration() == FtmBurstDuration::NO_PREFERENCE {
        return Ok(None);
    }
    FtmBurstDuration::from_wire(fields.duration().get()).map(Some)
}

/// The format; `None` of the code of no preference.
fn format_and_bandwidth(
    fields: FtmParameterFields,
) -> Result<Option<FtmFormatAndBandwidth>, FtmParameterError> {
    if fields.bandwidth() == U8::ZERO {
        return Ok(None);
    }
    FtmFormatAndBandwidth::from_wire(fields.bandwidth().get()).map(Some)
}

/// The bursts' period, which of a single burst is reserved.
const fn burst_period(fields: FtmParameterFields) -> BurstPeriod {
    if fields.bursts().get() == 0 {
        BurstPeriod::NONE
    } else {
        BurstPeriod::new(fields.burst_period())
    }
}

/// An FTM Request Action body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FtmRequest<'a> {
    pub trigger: FtmTrigger,
    pub information_elements: &'a [u8],
    pub parameters: Option<FtmRequestParameters>,
}

impl<'a> FtmRequest<'a> {
    /// Read `body`.
    ///
    /// # Errors
    ///
    /// Why it cannot be read.
    pub fn decode_body(body: &'a [u8]) -> Result<Self, FtmWireError> {
        let (&[_, _, trigger], information_elements) =
            validate_prefix::<FTM_REQUEST_PREFIX_LEN>(body, PublicAction::FTM_REQUEST)?;
        let trigger = FtmTrigger::from_wire(trigger)?;
        let parameters =
            find_parameters(information_elements, FtmRequestParameters::decode_element)?;
        Ok(Self {
            trigger,
            information_elements,
            parameters,
        })
    }
}

/// Encode the complete fixed-size initial request.
///
/// ```compile_fail,E0061
/// use oer_protocols_ieee80211_wire::ftm::{encode_initial_request, FtmRequestParameters, FtmWireError};
/// fn arbitrary_output(parameters: FtmRequestParameters, output: &mut [u8]) -> Result<usize, FtmWireError> {
///     encode_initial_request(parameters, output)
/// }
/// ```
///
/// ```
/// use oer_protocols_ieee80211_wire::ftm::{encode_initial_request, FtmRequestParameters, FTM_INITIAL_REQUEST_BODY_LEN};
/// fn complete_body(parameters: FtmRequestParameters) -> [u8; FTM_INITIAL_REQUEST_BODY_LEN] {
///     encode_initial_request(parameters)
/// }
/// ```
pub const fn encode_initial_request(
    parameters: FtmRequestParameters,
) -> [u8; FTM_INITIAL_REQUEST_BODY_LEN] {
    let mut output = [0; FTM_INITIAL_REQUEST_BODY_LEN];
    let [category, action, trigger, element @ ..] = &mut output;
    *category = ActionCategory::PUBLIC.value();
    *action = PublicAction::FTM_REQUEST.value();
    *trigger = FtmTrigger::StartOrContinue.wire().get();
    *element = parameters.encode_element();
    output
}

/// Encode a complete trigger request without a parameters element.
///
/// ```compile_fail,E0061
/// use oer_protocols_ieee80211_wire::ftm::{encode_request_trigger, FtmTrigger, FtmWireError};
/// fn arbitrary_output(trigger: FtmTrigger, output: &mut [u8]) -> Result<usize, FtmWireError> {
///     encode_request_trigger(trigger, output)
/// }
/// ```
///
/// ```
/// use oer_protocols_ieee80211_wire::ftm::{encode_request_trigger, FtmTrigger};
/// assert_eq!(encode_request_trigger(FtmTrigger::Stop), [4, 32, 0]);
/// assert_eq!(encode_request_trigger(FtmTrigger::StartOrContinue), [4, 32, 1]);
/// ```
pub const fn encode_request_trigger(trigger: FtmTrigger) -> [u8; FTM_REQUEST_PREFIX_LEN] {
    [
        ActionCategory::PUBLIC.value(),
        PublicAction::FTM_REQUEST.value(),
        trigger.wire().get(),
    ]
}

/// The clock of the station that answers: it takes the time of an FTM frame's departure (t1) and of
/// the arrival of its Ack (t4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmResponderClock {}

/// The clock of the station that asks: it takes the time of an FTM frame's arrival (t2) and of the
/// departure of its Ack (t3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmInitiatorClock {}

/// An instant of the clock `C` in picoseconds, modulo 2^48: about 281 s (IEEE Std 802.11-2024,
/// 9.6.7.33, the TOD and TOA fields).
///
/// One clock's is subtracted from its own alone:
///
/// ```compile_fail,E0308
/// use oer_protocols_ieee80211_wire::ftm::{FtmInitiatorClock, FtmInstant, FtmResponderClock};
/// fn across(t4: FtmInstant<FtmResponderClock>, t3: FtmInstant<FtmInitiatorClock>) {
///     let _ = t4.since(t3);
/// }
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FtmInstant<C>(U64<48>, PhantomData<fn() -> C>);

impl<C> FtmInstant<C> {
    /// The instant of a counter of `picoseconds`.
    pub const fn new(picoseconds: U64<48>) -> Self {
        Self(picoseconds, PhantomData)
    }

    /// The counter's picoseconds.
    pub const fn picoseconds(self) -> U64<48> {
        self.0
    }

    /// The time from `earlier` to this instant, if it is less than half of the counter's round.
    /// `None`: this instant is the earlier one, or so much time passed that nobody can tell.
    pub const fn since(self, earlier: Self) -> Option<FtmSpan<C>> {
        let round = U64::<48>::ONES.get();
        let passed = self.0.get().wrapping_sub(earlier.0.get()) & round;
        if passed <= round / 2 {
            Some(FtmSpan(passed, PhantomData))
        } else {
            None
        }
    }

    const fn decode(octets: [u8; 6]) -> Self {
        Self::new(FtmTimestampField::from_bytes(octets).picoseconds())
    }

    const fn encode(self) -> [u8; 6] {
        FtmTimestampField::from_bytes([0; 6])
            .with_picoseconds(self.0)
            .to_bytes()
    }
}

/// A time of the clock `C`, in picoseconds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FtmSpan<C>(u64, PhantomData<fn() -> C>);

impl<C> FtmSpan<C> {
    /// `picoseconds` of that clock.
    pub const fn from_picoseconds(picoseconds: u64) -> Self {
        Self(picoseconds, PhantomData)
    }

    /// The picoseconds.
    pub const fn picoseconds(self) -> u64 {
        self.0
    }

    /// This time less `other`; `None` if that is the longer.
    pub const fn checked_sub(self, other: Self) -> Option<Self> {
        match self.0.checked_sub(other.0) {
            Some(left) => Some(Self::from_picoseconds(left)),
            None => None,
        }
    }
}

/// How wrong a time may be, either way (IEEE Std 802.11-2024, 9.6.7.33, Equation (9-14)).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmErrorBound<C> {
    Unknown,
    /// By so much at the most.
    Within(FtmSpan<C>),
    /// By so much or more.
    AtLeast(FtmSpan<C>),
}

/// The Max TOD or TOA Error Exponent field.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FtmErrorExponent(U8<5>);

impl FtmErrorExponent {
    /// The field `exponent`.
    pub const fn new(exponent: U8<5>) -> Self {
        Self(exponent)
    }

    /// What it says of a time of the clock `C`.
    pub const fn bound<C>(self) -> FtmErrorBound<C> {
        match self.0.get() {
            0 => FtmErrorBound::Unknown,
            // The exponent is below 31, so nothing is shifted out.
            exponent @ 1..=30 => FtmErrorBound::Within(FtmSpan::from_picoseconds(
                1_u64.wrapping_shl(exponent.wrapping_sub(1) as u32),
            )),
            _ => FtmErrorBound::AtLeast(FtmSpan::from_picoseconds(1 << 30)),
        }
    }
}

/// Whether a time of departure is of the same time base as the last time of arrival.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmTimeBase {
    Continuous,
    /// It is not: the two cannot be compared.
    Broken,
}

/// The Dialog Token of an FTM frame that a follow-up comes to (IEEE Std 802.11-2024, 9.6.7.33). Zero
/// is no token.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FtmDialogToken(NonZeroU8);

impl FtmDialogToken {
    /// The token `value`.
    pub const fn new(value: NonZeroU8) -> Self {
        Self(value)
    }

    /// Its octet.
    pub const fn value(self) -> NonZeroU8 {
        self.0
    }

    /// That of the frame after this one: 255 is followed by 1.
    #[must_use]
    pub const fn next(self) -> Self {
        match self.0.checked_add(1) {
            Some(next) => Self(next),
            None => Self(NonZeroU8::MIN),
        }
    }

    const fn of_field(value: u8) -> Option<Self> {
        match NonZeroU8::new(value) {
            Some(value) => Some(Self(value)),
            None => None,
        }
    }

    const fn field(of: Option<Self>) -> u8 {
        match of {
            Some(Self(value)) => value.get(),
            None => 0,
        }
    }
}

/// What an FTM frame says of an earlier one: its times at the station that answers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FtmFollowUp {
    /// The earlier frame's token.
    pub token: FtmDialogToken,
    /// t1: that frame left.
    pub departure: FtmInstant<FtmResponderClock>,
    pub departure_error: FtmErrorExponent,
    pub time_base: FtmTimeBase,
    /// t4: its Ack came. `None`: the station says that it did not measure it.
    pub ack_arrival: Option<FtmInstant<FtmResponderClock>>,
    pub ack_arrival_error: FtmErrorExponent,
}

/// An FTM Action body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FtmMeasurement<'a> {
    /// This frame's token, for a follow-up; `None` of the last one of a session.
    pub dialog_token: Option<FtmDialogToken>,
    /// `None`: it follows no frame, and what the fields of the times hold is reserved.
    pub follow_up: Option<FtmFollowUp>,
    pub information_elements: &'a [u8],
    /// The answer to the request, in an initial frame.
    pub response: Option<FtmResponse>,
}

impl<'a> FtmMeasurement<'a> {
    /// Read `body`.
    ///
    /// # Errors
    ///
    /// Why it cannot be read.
    pub fn decode_body(body: &'a [u8]) -> Result<Self, FtmWireError> {
        let (
            &[
                _,
                _,
                dialog_token,
                follow_up,
                d0,
                d1,
                d2,
                d3,
                d4,
                d5,
                a0,
                a1,
                a2,
                a3,
                a4,
                a5,
                e0,
                e1,
                g0,
                g1,
            ],
            information_elements,
        ) = validate_prefix::<FTM_MEASUREMENT_PREFIX_LEN>(body, PublicAction::FTM)?;
        let departure = FtmDepartureErrorFields::from_bytes([e0, e1]);
        let arrival = FtmArrivalErrorFields::from_bytes([g0, g1]);
        let follow_up = FtmDialogToken::of_field(follow_up).map(|token| FtmFollowUp {
            token,
            departure: FtmInstant::decode([d0, d1, d2, d3, d4, d5]),
            departure_error: FtmErrorExponent::new(departure.exponent()),
            time_base: if departure.not_continuous() {
                FtmTimeBase::Broken
            } else {
                FtmTimeBase::Continuous
            },
            ack_arrival: arrival
                .invalid()
                .is_valid()
                .then(|| FtmInstant::decode([a0, a1, a2, a3, a4, a5])),
            ack_arrival_error: FtmErrorExponent::new(arrival.exponent()),
        });
        Ok(Self {
            dialog_token: FtmDialogToken::of_field(dialog_token),
            follow_up,
            information_elements,
            response: find_parameters(information_elements, FtmResponse::decode_element)?,
        })
    }
}

/// The fixed fields of an FTM Action body; its elements follow them.
pub const fn encode_measurement(
    dialog_token: Option<FtmDialogToken>,
    follow_up: Option<FtmFollowUp>,
) -> [u8; FTM_MEASUREMENT_PREFIX_LEN] {
    // Without a follow-up its fields are reserved.
    let (departure, arrival, departure_error, arrival_error) = match follow_up {
        None => ([0; 6], [0; 6], [0; 2], [0; 2]),
        Some(follow_up) => {
            let error = FtmDepartureErrorFields::from_bytes([0; 2])
                .with_exponent(follow_up.departure_error.0)
                .with_not_continuous(matches!(follow_up.time_base, FtmTimeBase::Broken));
            let arrival = FtmArrivalErrorFields::from_bytes([0; 2])
                .with_exponent(follow_up.ack_arrival_error.0);
            let (at, arrival) = match follow_up.ack_arrival {
                Some(at) => (at.encode(), arrival),
                None => ([0; 6], arrival.with_invalid(FtmArrivalValidity::Invalid)),
            };
            (
                follow_up.departure.encode(),
                at,
                error.to_bytes(),
                arrival.to_bytes(),
            )
        }
    };
    let follows = match follow_up {
        Some(follow_up) => follow_up.token.0.get(),
        None => 0,
    };
    let ([d0, d1, d2, d3, d4, d5], [a0, a1, a2, a3, a4, a5]) = (departure, arrival);
    let ([e0, e1], [g0, g1]) = (departure_error, arrival_error);
    [
        ActionCategory::PUBLIC.value(),
        PublicAction::FTM.value(),
        FtmDialogToken::field(dialog_token),
        follows,
        d0,
        d1,
        d2,
        d3,
        d4,
        d5,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        e0,
        e1,
        g0,
        g1,
    ]
}

/// Split the fixed `N`-byte prefix off `body` after checking its Public Action
/// category and action code.
fn validate_prefix<const N: usize>(
    body: &[u8],
    action: PublicAction,
) -> Result<(&[u8; N], &[u8]), FtmWireError> {
    let mut reader = oer_portable_values_wire::Reader::new(body);
    let prefix = reader
        .array::<N>()
        .map_err(|_| FtmWireError::BodyTooShort)?;
    let rest = reader.remaining();
    let (&category, tail) = prefix.split_first().ok_or(FtmWireError::BodyTooShort)?;
    let &public_action = tail.first().ok_or(FtmWireError::BodyTooShort)?;
    if ActionCategory::new(category) != ActionCategory::PUBLIC {
        return Err(FtmWireError::WrongCategory);
    }
    if PublicAction::new(public_action) != action {
        return Err(FtmWireError::WrongPublicAction);
    }
    Ok((prefix, rest))
}

fn find_parameters<T>(
    mut bytes: &[u8],
    decode: impl Fn(&[u8]) -> Result<T, FtmParameterError>,
) -> Result<Option<T>, FtmWireError> {
    let mut found = None;
    while !bytes.is_empty() {
        let mut reader = oer_portable_values_wire::Reader::new(bytes);
        let &[id, length] = reader
            .array::<2>()
            .map_err(|_| FtmWireError::MalformedInformationElement)?;
        let total = 2_usize
            .checked_add(usize::from(length))
            .ok_or(FtmWireError::MalformedInformationElement)?;
        let mut whole = oer_portable_values_wire::Reader::new(bytes);
        let element = whole
            .take(total)
            .map_err(|_| FtmWireError::MalformedInformationElement)?;
        let rest = whole.remaining();
        if ElementId::new(id) == ElementId::FTM_PARAMETERS {
            if found.is_some() {
                return Err(FtmWireError::DuplicateParametersElement);
            }
            found = Some(decode(element)?);
        }
        bytes = rest;
    }
    Ok(found)
}

oer_portable_values_wire::bitfield! {
    /// The Status Indication subfield (IEEE Std 802.11-2024, 9.4.2.166, Table 9-321).
    pub enum FtmStatusIndication: u8 [2] {
        Reserved = 0,
        Successful = 1,
        Incapable = 2,
        Failed = 3,
    }
}

oer_portable_values_wire::bitfield! {
    /// The Invalid Measurement subfield (IEEE Std 802.11-2024, 9.6.7.33). Its two reserved values do not
    /// say that the time is valid.
    pub enum FtmArrivalValidity: u8 [2] {
        Valid = 0,
        Invalid = 1,
        Reserved2 = 2,
        Reserved3 = 3,
    }
}

impl FtmArrivalValidity {
    const fn is_valid(self) -> bool {
        matches!(self, Self::Valid)
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.166 (FTM Parameters element). Bit 7, of secure ranging, and
    /// bits 48 and 49, of an EDMG format, are reserved here.
    pub struct FtmParameterFields[9] (little) {
        pub status, with_status: (FtmStatusIndication) = 0..2;
        pub retry, with_retry: (u8) = 2..7;
        pub bursts, with_bursts: (u8) = 8..12;
        duration, with_duration: (u8) = 12..16;
        min_delta, with_min_delta: {u8} = 16..24;
        partial_tsf, with_partial_tsf: {u16} = 24..40;
        pub no_partial_tsf, with_no_partial_tsf: bool = 40..41;
        pub asap_capable, with_asap_capable: bool = 41..42;
        pub asap, with_asap: bool = 42..43;
        pub ftms, with_ftms: (u8) = 43..48;
        pub bandwidth, with_bandwidth: (u8) = 50..56;
        burst_period, with_burst_period: {u16} = 56..72;
    }
}
oer_portable_values_wire::bitfield! {
    /// A Time of Departure or Time of Arrival field: 48 bits, in
    /// picoseconds.
    /// SOURCE: IEEE Std 802.11-2024, 9.6.7.33 (Fine Timing Measurement
    /// frame format).
    pub struct FtmTimestampField[6] (little) {
        picoseconds, with_picoseconds: (u64) = 0..48;
    }
}

/// The FTM Parameters element holding `fields`.
const fn parameters_element(fields: FtmParameterFields) -> [u8; FTM_PARAMETERS_ELEMENT_LEN] {
    let [f0, f1, f2, f3, f4, f5, f6, f7, f8] = fields.to_bytes();
    [
        ElementId::FTM_PARAMETERS.value(),
        const { crate::encoding::octet::<FTM_PARAMETERS_FIELD_LEN>() },
        f0,
        f1,
        f2,
        f3,
        f4,
        f5,
        f6,
        f7,
        f8,
    ]
}
oer_portable_values_wire::bitfield! {
    /// The TOD Error field. Bits 5 to 14 are reserved.
    /// SOURCE: IEEE Std 802.11-2024, 9.6.7.33 (Figure 9-1222).
    pub struct FtmDepartureErrorFields[2] (little) {
        pub exponent, with_exponent: (u8) = 0..5;
        pub not_continuous, with_not_continuous: bool = 15..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// The TOA Error field. Bits 7 to 15 are reserved.
    /// SOURCE: IEEE Std 802.11-2024, 9.6.7.33 (Figure 9-1223).
    pub struct FtmArrivalErrorFields[2] (little) {
        pub exponent, with_exponent: (u8) = 0..5;
        pub invalid, with_invalid: (FtmArrivalValidity) = 5..7;
    }
}

#[cfg(test)]
mod tests;
