//! Allocation-free IEEE 802.11 individual Target Wake Time action codec.
//!
//! This module deliberately implements only HE individual TWT negotiation
//! type zero. Wake-TBTT, broadcast TWT, NDP paging, MLO extensions and
//! restricted TWT have different variable layouts and are rejected rather
//! than interpreted as this fixed format.
//!
//! The field layout follows IEEE Std 802.11-2024, 9.4.2.198 and the public
//! definitions in Linux v6.1 `include/linux/ieee80211.h`: category 22,
//! actions 6/7, element 216, a 15-octet individual TWT element body and the
//! Request Type bit allocation. The teardown layout follows IEEE Std
//! 802.11-2024 Figure 9-1317: flow ID in bits 0..=2, negotiation type in
//! bits 5..=6 and Teardown All TWT in bit 7.
//!
//! Received bytes reach this module; nothing here panics on them.

use crate::action::{ActionCategory, S1gAction};
use crate::element::ElementId;
use crate::management::DialogToken;
use crate::tsf::Ieee80211Tsf;
use oer_portable_time_values::NonZeroDomainDuration;

pub const INDIVIDUAL_TWT_ELEMENT_BODY_LEN: u8 = 15;
pub const INDIVIDUAL_TWT_SETUP_BODY_LEN: usize = 20;
pub const INDIVIDUAL_TWT_TEARDOWN_BODY_LEN: usize = 3;
pub const INDIVIDUAL_TWT_FLOW_CAPACITY: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TwtWireError {
    InvalidLength { expected: usize, actual: usize },
    InvalidElement,
    UnsupportedAction(S1gAction),
    UnsupportedControl(u8),
    UnsupportedNegotiationType(TwtNegotiationType),
    UnsupportedSetupCommand(IndividualTwtSetupCommand),
    RequestCommandFromResponder,
    ResponseCommandFromRequester,
    ZeroWakeIntervalMantissa,
    ZeroWakeDuration,
    WakeDurationExceedsInterval,
    UnsupportedTwtChannel(u8),
    ReservedTeardownBits(u8),
    NonzeroFlowForTeardownAll(u8),
}

/// Three-bit individual TWT flow identifier.
/// Its closed value can select a cell of an exact eight-flow array without
/// turning the previously checked identifier back into an unchecked index.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[repr(transparent)]
pub struct IndividualTwtFlowId(FlowNumber);

oer_portable_values_wire::bitfield! {
    #[derive(Ord, PartialOrd)]
    enum FlowNumber: u8 [3] {
        Flow0 = 0,
        Flow1 = 1,
        Flow2 = 2,
        Flow3 = 3,
        Flow4 = 4,
        Flow5 = 5,
        Flow6 = 6,
        Flow7 = 7,
    }
}

impl IndividualTwtFlowId {
    /// Every representable flow, in wire order.
    pub const ALL: [Self; 8] = [
        Self(FlowNumber::Flow0),
        Self(FlowNumber::Flow1),
        Self(FlowNumber::Flow2),
        Self(FlowNumber::Flow3),
        Self(FlowNumber::Flow4),
        Self(FlowNumber::Flow5),
        Self(FlowNumber::Flow6),
        Self(FlowNumber::Flow7),
    ];
    pub const fn new(value: u8) -> Option<Self> {
        match oer_portable_values_bounded::bits::U8::new(value) {
            Ok(field) => Some(Self::from_field(field)),
            Err(_) => None,
        }
    }
    pub const fn get(self) -> u8 {
        self.0.encoding().get()
    }
    /// The flow a three-bit Flow Identifier field names: each of its eight
    /// values names one.
    pub const fn from_field(field: oer_portable_values_bounded::bits::U8<3>) -> Self {
        Self(FlowNumber::from_encoding(field))
    }
    /// The flow's three-bit Flow Identifier field.
    pub const fn field(self) -> oer_portable_values_bounded::bits::U8<3> {
        self.0.encoding()
    }
    /// Select a cell of the exact eight-entry array by the closed identifier.
    pub const fn select<T>(self, entries: &[T; 8]) -> &T {
        let [a, b, c, d, e, f, g, h] = entries;
        match self.0 {
            FlowNumber::Flow0 => a,
            FlowNumber::Flow1 => b,
            FlowNumber::Flow2 => c,
            FlowNumber::Flow3 => d,
            FlowNumber::Flow4 => e,
            FlowNumber::Flow5 => f,
            FlowNumber::Flow6 => g,
            FlowNumber::Flow7 => h,
        }
    }
    /// Select a cell of the exact eight-entry array by the closed identifier.
    pub const fn select_mut<T>(self, entries: &mut [T; 8]) -> &mut T {
        let [a, b, c, d, e, f, g, h] = entries;
        match self.0 {
            FlowNumber::Flow0 => a,
            FlowNumber::Flow1 => b,
            FlowNumber::Flow2 => c,
            FlowNumber::Flow3 => d,
            FlowNumber::Flow4 => e,
            FlowNumber::Flow5 => f,
            FlowNumber::Flow6 => g,
            FlowNumber::Flow7 => h,
        }
    }
}

oer_portable_values_wire::bitfield! {
    /// TWT Setup Command values from the two-byte Request Type field (IEEE
    /// Std 802.11-2024, 9.4.2.198, Table 9-347).
    pub enum IndividualTwtSetupCommand: u8 [3] {
        Request = 0,
        Suggest = 1,
        Demand = 2,
        Grouping = 3,
        Accept = 4,
        Alternate = 5,
        Dictate = 6,
        Reject = 7,
    }
}

impl IndividualTwtSetupCommand {
    pub const fn is_requester_command(self) -> bool {
        matches!(self, Self::Request | Self::Suggest | Self::Demand)
    }

    pub const fn is_responder_command(self) -> bool {
        matches!(
            self,
            Self::Accept | Self::Alternate | Self::Dictate | Self::Reject
        )
    }
}

/// The Trigger subfield of a TWT Request Type field: the agreement's
/// service periods carry Trigger frames, or none (IEEE Std 802.11-2024,
/// 9.4.2.198).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndividualTwtTrigger {
    TriggerEnabled,
    NonTriggerEnabled,
}

/// The Implicit subfield of a TWT Request Type field: each next wake follows
/// by the wake interval, or each is announced explicitly (IEEE Std
/// 802.11-2024, 9.4.2.198).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndividualTwtImplicit {
    Implicit,
    Explicit,
}

/// The TWT Protection subfield of a TWT Request Type field (IEEE Std
/// 802.11-2024, 9.4.2.198).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndividualTwtProtection {
    Protected,
    Unprotected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndividualTwtFlowType {
    Announced,
    Unannounced,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TwtWakeDurationUnit {
    Micros256,
    Tu1024,
}

impl TwtWakeDurationUnit {
    /// `count` of this unit, as a span of the TSF.
    pub const fn span(self, count: u8) -> crate::tsf::TsfDuration {
        match self {
            // A `u8` of 256 µs is below 2^16 µs.
            Self::Micros256 => {
                crate::tsf::TsfDuration::from_micros((count as u64).wrapping_mul(256))
            }
            Self::Tu1024 => crate::tsf::TimeUnits::new(count as u16).span(),
        }
    }
}

impl TwtControlFields {
    /// A requester's control: no responder power save, information frames
    /// enabled, a wake duration in units of 256 us.
    pub const REQUEST: Self = Self::from_bytes([0]);

    /// The unit of the Nominal Minimum TWT Wake Duration.
    pub const fn wake_duration_unit(self) -> TwtWakeDurationUnit {
        if self.duration_unit() {
            TwtWakeDurationUnit::Tu1024
        } else {
            TwtWakeDurationUnit::Micros256
        }
    }

    /// The control field of an individual TWT of negotiation type zero,
    /// without NDP paging and with its reserved bits clear: the supported
    /// fixed portion.
    const fn supported(value: u8) -> Result<Self, TwtWireError> {
        let fields = Self::from_bytes([value]);
        let negotiation_type = fields.negotiation_type();
        if !matches!(negotiation_type, TwtNegotiationType::Individual) {
            return Err(TwtWireError::UnsupportedNegotiationType(negotiation_type));
        }
        if fields.ndp_paging() || fields.reserved() != 0 {
            return Err(TwtWireError::UnsupportedControl(value));
        }
        Ok(fields)
    }
}

/// How often a service period comes and how long it lasts (IEEE Std 802.11-2024, 9.4.2.198): neither
/// is nothing, and the period is no longer than its interval.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TwtWakeSchedule {
    interval: NonZeroDomainDuration<Ieee80211Tsf>,
    duration: NonZeroDomainDuration<Ieee80211Tsf>,
}

impl TwtWakeSchedule {
    /// A period of `duration` every `interval`.
    ///
    /// # Errors
    ///
    /// One of the two is nothing, or the period is longer than its interval.
    pub const fn new(
        interval: crate::tsf::TsfDuration,
        duration: crate::tsf::TsfDuration,
    ) -> Result<Self, TwtWireError> {
        let Some(interval) = NonZeroDomainDuration::new(interval) else {
            return Err(TwtWireError::ZeroWakeIntervalMantissa);
        };
        let Some(duration) = NonZeroDomainDuration::new(duration) else {
            return Err(TwtWireError::ZeroWakeDuration);
        };
        if interval.get().is_shorter_than(duration.get()) {
            return Err(TwtWireError::WakeDurationExceedsInterval);
        }
        Ok(Self { interval, duration })
    }

    /// The TWT Wake Interval.
    pub const fn interval(self) -> NonZeroDomainDuration<Ieee80211Tsf> {
        self.interval
    }

    /// The Nominal Minimum TWT Wake Duration.
    pub const fn duration(self) -> NonZeroDomainDuration<Ieee80211Tsf> {
        self.duration
    }
}

/// One fixed individual TWT parameter set: its Request Type field and the
/// fields after it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IndividualTwtParameterSet {
    pub request: TwtRequestFields,
    /// The Target Wake Time: an instant of the TSF (IEEE Std 802.11-2024,
    /// 9.4.2.198).
    pub target_wake_time: crate::tsf::TsfInstant,
    pub nominal_minimum_wake_duration: u8,
    pub wake_interval_mantissa: u16,
    pub twt_channel: u8,
}

impl IndividualTwtParameterSet {
    pub const fn requesting_sta(self) -> bool {
        self.request.requesting_sta()
    }

    pub const fn setup_command(self) -> IndividualTwtSetupCommand {
        self.request.setup_command()
    }

    pub const fn trigger(self) -> IndividualTwtTrigger {
        if self.request.trigger() {
            IndividualTwtTrigger::TriggerEnabled
        } else {
            IndividualTwtTrigger::NonTriggerEnabled
        }
    }

    pub const fn implicit(self) -> IndividualTwtImplicit {
        if self.request.implicit() {
            IndividualTwtImplicit::Implicit
        } else {
            IndividualTwtImplicit::Explicit
        }
    }

    pub const fn flow_type(self) -> IndividualTwtFlowType {
        if self.request.flow_type() {
            IndividualTwtFlowType::Unannounced
        } else {
            IndividualTwtFlowType::Announced
        }
    }

    pub const fn flow_id(self) -> IndividualTwtFlowId {
        IndividualTwtFlowId::from_field(self.request.flow_id())
    }

    pub const fn protection(self) -> IndividualTwtProtection {
        if self.request.protection() {
            IndividualTwtProtection::Protected
        } else {
            IndividualTwtProtection::Unprotected
        }
    }

    /// How often the service period comes and how long it lasts, by the unit of `control`.
    ///
    /// # Errors
    ///
    /// One of the two is nothing, or the period is longer than its interval.
    const fn schedule(self, control: TwtControlFields) -> Result<TwtWakeSchedule, TwtWireError> {
        // The exponent's five bits shift a sixteen-bit mantissa within 64.
        let interval = crate::tsf::TsfDuration::from_micros(
            (self.wake_interval_mantissa as u64) << self.request.wake_interval_exponent().get(),
        );
        let duration = control
            .wake_duration_unit()
            .span(self.nominal_minimum_wake_duration);
        TwtWakeSchedule::new(interval, duration)
    }

    /// The set as a frame of `control` carries it.
    const fn checked(self, control: TwtControlFields) -> Result<Self, TwtWireError> {
        let command = self.setup_command();
        if matches!(command, IndividualTwtSetupCommand::Grouping) {
            return Err(TwtWireError::UnsupportedSetupCommand(
                IndividualTwtSetupCommand::Grouping,
            ));
        }
        if self.requesting_sta() && !command.is_requester_command() {
            return Err(TwtWireError::ResponseCommandFromRequester);
        }
        if !self.requesting_sta() && !command.is_responder_command() {
            return Err(TwtWireError::RequestCommandFromResponder);
        }
        if self.twt_channel != 0 {
            return Err(TwtWireError::UnsupportedTwtChannel(self.twt_channel));
        }
        if !matches!(command, IndividualTwtSetupCommand::Reject)
            && let Err(error) = self.schedule(control)
        {
            return Err(error);
        }
        Ok(self)
    }

    fn parse(request: TwtRequestFields, bytes: [u8; 12]) -> Self {
        let fields = IndividualTwtFields::from_bytes(bytes);
        Self {
            request,
            target_wake_time: crate::tsf::TsfInstant::from_micros(fields.target_wake_time()),
            nominal_minimum_wake_duration: fields.nominal_minimum_wake_duration(),
            wake_interval_mantissa: fields.wake_interval_mantissa(),
            twt_channel: fields.twt_channel(),
        }
    }

    /// The fields after the Request Type, as they appear on air.
    const fn fields(self) -> IndividualTwtFields {
        IndividualTwtFields::from_bytes([0; 12])
            .with_target_wake_time(self.target_wake_time.as_micros())
            .with_nominal_minimum_wake_duration(self.nominal_minimum_wake_duration)
            .with_wake_interval_mantissa(self.wake_interval_mantissa)
            .with_twt_channel(self.twt_channel)
    }
}

/// One individual TWT Setup Action frame, checked: a command of its sender, on no channel of its own,
/// and with a schedule unless it is a Reject.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IndividualTwtSetup {
    dialog_token: DialogToken,
    control: TwtControlFields,
    parameters: IndividualTwtParameterSet,
}

impl IndividualTwtSetup {
    /// The frame of these fields.
    ///
    /// # Errors
    ///
    /// What of them the frame cannot carry.
    pub const fn new(
        dialog_token: DialogToken,
        control: TwtControlFields,
        parameters: IndividualTwtParameterSet,
    ) -> Result<Self, TwtWireError> {
        let [bits] = control.to_bytes();
        let control = match TwtControlFields::supported(bits) {
            Ok(control) => control,
            Err(error) => return Err(error),
        };
        match parameters.checked(control) {
            Ok(parameters) => Ok(Self {
                dialog_token,
                control,
                parameters,
            }),
            Err(error) => Err(error),
        }
    }

    pub const fn dialog_token(self) -> DialogToken {
        self.dialog_token
    }

    pub const fn control(self) -> TwtControlFields {
        self.control
    }

    pub const fn parameters(self) -> IndividualTwtParameterSet {
        self.parameters
    }

    /// When the service periods come; `None` of a Reject without one.
    pub const fn schedule(self) -> Option<TwtWakeSchedule> {
        match self.parameters.schedule(self.control) {
            Ok(schedule) => Some(schedule),
            Err(_) => None,
        }
    }

    /// The same frame for `flow`, with the token `dialog_token`: neither is of what is checked.
    #[must_use]
    pub const fn of_flow(self, flow: IndividualTwtFlowId, dialog_token: DialogToken) -> Self {
        Self {
            dialog_token,
            parameters: IndividualTwtParameterSet {
                request: self.parameters.request.with_flow_id(flow.field()),
                ..self.parameters
            },
            ..self
        }
    }

    /// The Action body.
    pub const fn body(self) -> [u8; INDIVIDUAL_TWT_SETUP_BODY_LEN] {
        let [control] = self.control.to_bytes();
        let [r0, r1] = self.parameters.request.to_bytes();
        let [p0, p1, p2, p3, p4, p5, p6, p7, p8, p9, p10, p11] =
            self.parameters.fields().to_bytes();
        // SOURCE: IEEE Std 802.11-2024, 9.6.24.8 (TWT Setup frame format):
        // Category, S1G Action, Dialog Token, then the TWT element (9.4.2.198)
        // with Control, Request Type, Target Wake Time, Nominal Minimum TWT
        // Wake Duration, TWT Wake Interval Mantissa and TWT Channel.
        [
            ActionCategory::S1G.value(),
            S1gAction::TWT_SETUP.value(),
            self.dialog_token.value(),
            ElementId::TWT.value(),
            INDIVIDUAL_TWT_ELEMENT_BODY_LEN,
            control,
            r0,
            r1,
            p0,
            p1,
            p2,
            p3,
            p4,
            p5,
            p6,
            p7,
            p8,
            p9,
            p10,
            p11,
        ]
    }

    pub fn parse(body: &[u8]) -> Result<Self, TwtWireError> {
        let &[
            category,
            action,
            dialog_token,
            element_id,
            element_length,
            control,
            request_type_low,
            request_type_high,
            parameters @ ..,
        ] = <&[u8; INDIVIDUAL_TWT_SETUP_BODY_LEN]>::try_from(body).map_err(|_| {
            TwtWireError::InvalidLength {
                expected: INDIVIDUAL_TWT_SETUP_BODY_LEN,
                actual: body.len(),
            }
        })?;
        if ActionCategory::new(category) != ActionCategory::S1G
            || S1gAction::new(action) != S1gAction::TWT_SETUP
            || ElementId::new(element_id) != ElementId::TWT
            || element_length != INDIVIDUAL_TWT_ELEMENT_BODY_LEN
        {
            return Err(TwtWireError::InvalidElement);
        }
        Self::new(
            DialogToken::new(dialog_token),
            TwtControlFields::from_bytes([control]),
            IndividualTwtParameterSet::parse(
                TwtRequestFields::from_bytes([request_type_low, request_type_high]),
                parameters,
            ),
        )
    }
}

/// An individual TWT Teardown Action frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndividualTwtTeardown {
    /// This flow ends.
    One(IndividualTwtFlowId),
    /// Every flow does.
    All,
}

impl IndividualTwtTeardown {
    /// Whether `flow` ends.
    pub fn ends(self, flow: IndividualTwtFlowId) -> bool {
        match self {
            Self::One(one) => one == flow,
            Self::All => true,
        }
    }

    /// The Action body.
    pub const fn body(self) -> [u8; INDIVIDUAL_TWT_TEARDOWN_BODY_LEN] {
        let none = TwtTeardownFields::from_bytes([0]);
        let [fields] = match self {
            Self::One(flow) => none.with_flow_id(flow.field()),
            Self::All => none.with_all(true),
        }
        .to_bytes();
        [
            ActionCategory::S1G.value(),
            S1gAction::TWT_TEARDOWN.value(),
            fields,
        ]
    }

    pub fn parse(body: &[u8]) -> Result<Self, TwtWireError> {
        let &[category, action, flags] = <&[u8; INDIVIDUAL_TWT_TEARDOWN_BODY_LEN]>::try_from(body)
            .map_err(|_| TwtWireError::InvalidLength {
                expected: INDIVIDUAL_TWT_TEARDOWN_BODY_LEN,
                actual: body.len(),
            })?;
        if ActionCategory::new(category) != ActionCategory::S1G
            || S1gAction::new(action) != S1gAction::TWT_TEARDOWN
        {
            return Err(TwtWireError::InvalidElement);
        }
        let negotiation_type = TwtTeardownFields::from_bytes([flags]).negotiation_type();
        if !matches!(negotiation_type, TwtNegotiationType::Individual) {
            return Err(TwtWireError::UnsupportedNegotiationType(negotiation_type));
        }
        if TwtTeardownFields::from_bytes([flags]).reserved() != 0 {
            return Err(TwtWireError::ReservedTeardownBits(flags));
        }
        let flow_value = TwtTeardownFields::from_bytes([flags]).flow_id();
        match (
            TwtTeardownFields::from_bytes([flags]).all(),
            flow_value.get(),
        ) {
            (false, _) => Ok(Self::One(IndividualTwtFlowId::from_field(flow_value))),
            (true, 0) => Ok(Self::All),
            (true, flow) => Err(TwtWireError::NonzeroFlowForTeardownAll(flow)),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndividualTwtAction {
    Setup(IndividualTwtSetup),
    Teardown(IndividualTwtTeardown),
}

/// True only for the two action codes owned by this codec.
pub fn is_individual_twt_action_candidate(body: &[u8]) -> bool {
    let Some(&[category, action]) = body.first_chunk::<2>() else {
        return false;
    };
    ActionCategory::new(category) == ActionCategory::S1G
        && matches!(
            S1gAction::new(action),
            S1gAction::TWT_SETUP | S1gAction::TWT_TEARDOWN
        )
}

pub fn parse_individual_twt_action(body: &[u8]) -> Result<IndividualTwtAction, TwtWireError> {
    let Some(&[category, action]) = body.first_chunk::<2>() else {
        return Err(TwtWireError::InvalidElement);
    };
    if ActionCategory::new(category) != ActionCategory::S1G {
        return Err(TwtWireError::InvalidElement);
    }
    match S1gAction::new(action) {
        S1gAction::TWT_SETUP => IndividualTwtSetup::parse(body).map(IndividualTwtAction::Setup),
        S1gAction::TWT_TEARDOWN => {
            IndividualTwtTeardown::parse(body).map(IndividualTwtAction::Teardown)
        }
        action => Err(TwtWireError::UnsupportedAction(action)),
    }
}

oer_portable_values_wire::bitfield! {
    /// What a TWT element, or a teardown, is about.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.198, Table 9-346 (Negotiation
    /// Type subfield).
    #[derive(Hash)]
    pub enum TwtNegotiationType: u8 [2] {
        /// The service periods of two stations.
        Individual = 0,
        /// The next beacon that a station wakes for.
        WakeTbtt = 1,
        /// The broadcast schedules that a beacon announces.
        BroadcastSchedules = 2,
        /// A station's part in a broadcast schedule.
        BroadcastMembership = 3,
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.198 (TWT element).
    pub struct TwtControlFields[1] (little) {
        pub ndp_paging, with_ndp_paging: bool = 0..1;
        pub responder_pm, with_responder_pm: bool = 1..2;
        pub negotiation_type, with_negotiation_type: (TwtNegotiationType) = 2..4;
        pub information_disabled, with_information_disabled: bool = 4..5;
        pub duration_unit, with_duration_unit: bool = 5..6;
        pub reserved, with_reserved: u8 = 6..8;
    }
}

oer_portable_values_wire::bitfield! {
    /// An individual TWT parameter set's fields after its Request Type.
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.198 (TWT element, Figure 9-789):
    /// Target Wake Time, Nominal Minimum TWT Wake Duration, TWT Wake
    /// Interval Mantissa and TWT Channel.
    pub struct IndividualTwtFields[12] (little) {
        target_wake_time, with_target_wake_time: {u64} = 0..64;
        nominal_minimum_wake_duration, with_nominal_minimum_wake_duration: {u8} = 64..72;
        wake_interval_mantissa, with_wake_interval_mantissa: {u16} = 72..88;
        pub twt_channel, with_twt_channel: {u8} = 88..96;
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.198 (TWT Request Type field).
    pub struct TwtRequestFields[2] (little) {
        pub requesting_sta, with_requesting_sta: bool = 0..1;
        pub setup_command, with_setup_command: (IndividualTwtSetupCommand) = 1..4;
        pub trigger, with_trigger: bool = 4..5;
        pub implicit, with_implicit: bool = 5..6;
        pub flow_type, with_flow_type: bool = 6..7;
        pub flow_id, with_flow_id: (u8) = 7..10;
        pub wake_interval_exponent, with_wake_interval_exponent: (u8) = 10..15;
        pub protection, with_protection: bool = 15..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, Figure 9-1317 (TWT Teardown field).
    pub struct TwtTeardownFields[1] (little) {
        pub flow_id, with_flow_id: (u8) = 0..3;
        pub reserved, with_reserved: u8 = 3..5;
        pub negotiation_type, with_negotiation_type: (TwtNegotiationType) = 5..7;
        pub all, with_all: bool = 7..8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each flow and setup command is its three-bit field, both ways.
    #[test]
    fn flows_and_commands_are_their_fields() {
        for (index, flow) in IndividualTwtFlowId::ALL.into_iter().enumerate() {
            assert_eq!(usize::from(flow.field().get()), index);
            assert_eq!(IndividualTwtFlowId::from_field(flow.field()), flow);
        }
        for value in 0..8 {
            let field = oer_portable_values_bounded::bits::U8::<3>::new(value).unwrap();
            assert_eq!(
                IndividualTwtSetupCommand::from_encoding(field).encoding(),
                field
            );
        }
    }

    #[test]
    fn a_rejected_setup_with_the_largest_exponent_round_trips() {
        let setup = IndividualTwtSetup::new(
            DialogToken::new(9),
            TwtControlFields::REQUEST,
            IndividualTwtParameterSet {
                request: TwtRequestFields::from_bytes([0; 2])
                    .with_setup_command(IndividualTwtSetupCommand::Reject)
                    .with_flow_id(IndividualTwtFlowId::ALL[0].field())
                    .with_wake_interval_exponent(
                        oer_portable_values_bounded::bits::U8::constant::<31>(),
                    ),
                target_wake_time: crate::tsf::TsfInstant::from_micros(0),
                nominal_minimum_wake_duration: 0,
                wake_interval_mantissa: 0,
                twt_channel: 0,
            },
        )
        .unwrap();
        assert_eq!(setup.schedule(), None);
        assert_eq!(IndividualTwtSetup::parse(&setup.body()), Ok(setup));
    }

    #[test]
    fn a_setup_body_has_the_bytes_of_every_field() {
        let setup = IndividualTwtSetup::new(
            DialogToken::new(9),
            TwtControlFields::REQUEST
                .with_responder_pm(true)
                .with_information_disabled(true)
                .with_duration_unit(true),
            IndividualTwtParameterSet {
                request: TwtRequestFields::from_bytes([0; 2])
                    .with_requesting_sta(true)
                    .with_setup_command(IndividualTwtSetupCommand::Demand)
                    .with_trigger(true)
                    .with_implicit(true)
                    .with_flow_type(true)
                    .with_flow_id(IndividualTwtFlowId::ALL[5].field())
                    .with_wake_interval_exponent(oer_portable_values_bounded::bits::U8::constant::<
                        10,
                    >())
                    .with_protection(true),
                target_wake_time: crate::tsf::TsfInstant::from_micros(0x0123_4567_89ab_cdef),
                nominal_minimum_wake_duration: 0x40,
                wake_interval_mantissa: 0x1234,
                twt_channel: 0,
            },
        )
        .unwrap();
        let body = [
            0x16, 0x06, 0x09, 0xd8, 0x0f, 0x32, 0xf5, 0xaa, 0xef, 0xcd, 0xab, 0x89, 0x67, 0x45,
            0x23, 0x01, 0x40, 0x34, 0x12, 0x00,
        ];
        assert_eq!(setup.body(), body);
        assert_eq!(IndividualTwtSetup::parse(&body), Ok(setup));
    }

    #[test]
    fn a_request_type_names_each_command_flow_and_flow_type() {
        for (index, &flow) in IndividualTwtFlowId::ALL.iter().enumerate() {
            let request = TwtRequestFields::from_bytes([0; 2]).with_flow_id(flow.field());
            let parameters = IndividualTwtParameterSet {
                request,
                target_wake_time: crate::tsf::TsfInstant::from_micros(0),
                nominal_minimum_wake_duration: 0,
                wake_interval_mantissa: 0,
                twt_channel: 0,
            };
            assert_eq!(parameters.flow_id(), flow);
            assert_eq!(usize::from(flow.get()), index);
        }
        for command in [
            IndividualTwtSetupCommand::Request,
            IndividualTwtSetupCommand::Suggest,
            IndividualTwtSetupCommand::Demand,
            IndividualTwtSetupCommand::Grouping,
            IndividualTwtSetupCommand::Accept,
            IndividualTwtSetupCommand::Alternate,
            IndividualTwtSetupCommand::Dictate,
            IndividualTwtSetupCommand::Reject,
        ] {
            assert_eq!(
                IndividualTwtSetupCommand::from_encoding(command.encoding()),
                command
            );
        }
        let parameters = |request| IndividualTwtParameterSet {
            request,
            target_wake_time: crate::tsf::TsfInstant::from_micros(0),
            nominal_minimum_wake_duration: 0,
            wake_interval_mantissa: 0,
            twt_channel: 0,
        };
        let announced = TwtRequestFields::from_bytes([0; 2]);
        assert_eq!(
            parameters(announced).flow_type(),
            IndividualTwtFlowType::Announced
        );
        assert_eq!(
            parameters(announced.with_flow_type(true)).flow_type(),
            IndividualTwtFlowType::Unannounced
        );
        assert_eq!(
            TwtControlFields::REQUEST.wake_duration_unit(),
            TwtWakeDurationUnit::Micros256
        );
        assert_eq!(
            TwtControlFields::REQUEST
                .with_duration_unit(true)
                .wake_duration_unit(),
            TwtWakeDurationUnit::Tu1024
        );
    }

    /// The category and the action each refuse a body alone, for either
    /// frame and for the parser of both.
    #[test]
    fn a_body_of_another_category_or_action_is_refused() {
        let setup = |category, action| {
            let mut body = [0_u8; INDIVIDUAL_TWT_SETUP_BODY_LEN];
            body[..5].copy_from_slice(&[
                category,
                action,
                1,
                ElementId::TWT.value(),
                INDIVIDUAL_TWT_ELEMENT_BODY_LEN,
            ]);
            body
        };
        for (category, action) in [(21, 6), (22, 7)] {
            assert_eq!(
                IndividualTwtSetup::parse(&setup(category, action)),
                Err(TwtWireError::InvalidElement)
            );
        }
        for (category, action) in [(21, 7), (22, 6)] {
            assert_eq!(
                IndividualTwtTeardown::parse(&[category, action, 0]),
                Err(TwtWireError::InvalidElement)
            );
        }
        assert!(IndividualTwtTeardown::parse(&[22, 7, 0]).is_ok());
        assert!(parse_individual_twt_action(&[22, 7, 0]).is_ok());
        assert_eq!(
            parse_individual_twt_action(&[21, 7, 0]),
            Err(TwtWireError::InvalidElement)
        );
        assert_eq!(
            parse_individual_twt_action(&[22, 5, 0]),
            Err(TwtWireError::UnsupportedAction(S1gAction::new(5)))
        );
        for (body, candidate) in [
            (&[22, 6][..], true),
            (&[22, 7], true),
            (&[22, 5], false),
            (&[21, 6], false),
            (&[22], false),
            (&[], false),
        ] {
            assert_eq!(is_individual_twt_action_candidate(body), candidate);
        }
    }

    #[test]
    fn every_prefix_of_an_action_body_is_handled() {
        let mut setup = [0_u8; INDIVIDUAL_TWT_SETUP_BODY_LEN];
        setup[0] = ActionCategory::S1G.value();
        setup[1] = S1gAction::TWT_SETUP.value();
        setup[3] = ElementId::TWT.value();
        setup[4] = INDIVIDUAL_TWT_ELEMENT_BODY_LEN;
        let teardown = [
            ActionCategory::S1G.value(),
            S1gAction::TWT_TEARDOWN.value(),
            0,
        ];
        for len in 0..=setup.len() {
            let setup = &setup[..len];
            let _ = parse_individual_twt_action(setup);
            let _ = IndividualTwtSetup::parse(setup);
            let _ = IndividualTwtTeardown::parse(&teardown[..len.min(teardown.len())]);
        }
    }

    /// A teardown is of one flow or of all: all of them name no flow.
    #[test]
    fn a_teardown_is_its_octet() {
        for flow in IndividualTwtFlowId::ALL {
            let one = IndividualTwtTeardown::One(flow);
            assert_eq!(one.body(), [22, 7, flow.get()]);
            assert_eq!(IndividualTwtTeardown::parse(&one.body()), Ok(one));
            let ends = IndividualTwtFlowId::ALL.map(|other| one.ends(other));
            assert_eq!(ends.iter().filter(|ends| **ends).count(), 1);
            assert!(one.ends(flow) && IndividualTwtTeardown::All.ends(flow));
        }
        let all = IndividualTwtTeardown::All;
        assert_eq!(all.body(), [22, 7, 0x80]);
        assert_eq!(IndividualTwtTeardown::parse(&all.body()), Ok(all));
        for (octet, error) in [
            (0x83, TwtWireError::NonzeroFlowForTeardownAll(3)),
            (0x08, TwtWireError::ReservedTeardownBits(0x08)),
        ] {
            assert_eq!(IndividualTwtTeardown::parse(&[22, 7, octet]), Err(error));
        }
    }

    /// A service period may last its whole interval, never longer.
    #[test]
    fn a_wake_duration_may_equal_its_interval() {
        let schedule = |mantissa: u16| {
            let parameters = IndividualTwtParameterSet {
                request: TwtRequestFields::from_bytes([0; 2])
                    .with_requesting_sta(true)
                    .with_setup_command(IndividualTwtSetupCommand::Request),
                target_wake_time: crate::tsf::TsfInstant::from_micros(0),
                nominal_minimum_wake_duration: 1,
                wake_interval_mantissa: mantissa,
                twt_channel: 0,
            };
            IndividualTwtSetup::new(DialogToken::new(1), TwtControlFields::REQUEST, parameters)
                .map(|setup| setup.schedule())
        };
        // One unit of 256 µs against an interval of 256 and of 255 µs.
        let micros = crate::tsf::TsfDuration::from_micros;
        for interval in [256, 257] {
            let expected = TwtWakeSchedule::new(micros(interval.into()), micros(256)).unwrap();
            assert_eq!(schedule(interval), Ok(Some(expected)));
            assert_eq!(expected.interval().get(), micros(interval.into()));
            assert_eq!(expected.duration().get(), micros(256));
        }
        assert_eq!(
            schedule(255),
            Err(TwtWireError::WakeDurationExceedsInterval)
        );
        assert_eq!(schedule(0), Err(TwtWireError::ZeroWakeIntervalMantissa));
        assert_eq!(
            TwtWakeSchedule::new(micros(1), micros(0)),
            Err(TwtWireError::ZeroWakeDuration)
        );
    }
}
