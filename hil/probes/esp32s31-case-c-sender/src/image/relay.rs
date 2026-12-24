//! MEASURE: case H of `tasks/754` (a frame goes out of the buffer it came in), and the HE state of
//! `tasks/750` on an image that sends.
use super::transmit::{Received, Sender, install_key, remove_key};
use super::{Arena, BYTES, Duration, Failure, Ring, SPARES, SenderRx, Timer, service, wait_micros};
use oer_portable_time_contracts_settle::SettleCounter;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::OpenMac;
use oer_soc_espressif_family_radio_ieee80211_receive_list::Offered;
use service::{Behind, EchoCounts, OtherOctet, RelayCounts, RelayedBody, RingCounts};

/// The buffers the CPU holds.
pub(super) type Spares = heapless::Vec<Received, SPARES>;

/// What the two cases take of the run beside the transmit half.
pub(super) struct Own<'a> {
    pub(super) ring: &'a mut Ring,
    pub(super) arena: Arena<SenderRx, BYTES>,
    pub(super) spares: &'a mut Spares,
    pub(super) station: [u8; 6],
    pub(super) peer: [u8; 6],
}

/// How long an answer is awaited.
const BACK_MS: u32 = 40;
/// The room of the MIC and the FCS.
const TAIL: usize = 12;

impl Own<'_> {
    /// The next single unit of the ring, its buffer exchanged for a spare.
    fn take(&mut self, counter: &impl SettleCounter, counts: &mut RingCounts) -> Option<Received> {
        let spare = self.spares.pop()?;
        let mut service = self.ring.service(counter);
        let mut walk = service.walk();
        let mut spare = Some(spare);
        let mut came = None;
        while came.is_none() {
            match walk.next_unit() {
                None => break,
                Some(Offered::Chain(chain)) => {
                    counts.chains = counts.chains.saturating_add(1);
                    if chain.discard().is_err() {
                        counts.blocked = counts.blocked.saturating_add(1);
                        break;
                    }
                }
                Some(Offered::Single(unit)) => match unit.exchange() {
                    Ok(exchange) => came = spare.take().map(|spare| exchange.rebind(spare)),
                    Err(_) => {
                        counts.blocked = counts.blocked.saturating_add(1);
                        break;
                    }
                },
            }
        }
        if walk.end().is_err() {
            counts.anomalies = counts.anomalies.saturating_add(1);
        }
        if let Some(spare) = spare {
            self.give(spare);
        }
        came
    }

    fn give(&mut self, handle: Received) {
        // As many slots as spares: always taken.
        let _all = self.spares.push(handle);
    }

    /// The next of the peer's QoS Data frames of the case's length to this station.
    fn frame(&mut self, counter: &impl SettleCounter, counts: &mut RingCounts) -> Option<Received> {
        while let Some(handle) = self.take(counter, counts) {
            let frame = self.arena.bytes(&handle);
            if frame.len() >= service::ECHO_OCTETS
                && frame.first() == Some(&0x88)
                && frame.get(4..10) == Some(&self.station[..])
                && frame.get(10..16) == Some(&self.peer[..])
            {
                return Some(handle);
            }
            counts.foreign = counts.foreign.saturating_add(1);
            self.give(handle);
        }
        None
    }

    /// The receive header's `RX_STATE`, the fourth octet from its end.
    fn state(&self, handle: &Received) -> u32 {
        let header = self.arena.floor(handle).copy::<64>();
        header.get(60).copied().map_or(u32::MAX, u32::from)
    }
}

/// The header of a sealed QoS Data frame of best effort and its CCMP header (IEEE Std 802.11-2020,
/// 9.3.2.1 and 12.5.3.2), packet number `pn`, key 0.
fn header(to: [u8; 6], from: [u8; 6], sequence: u16, pn: u16) -> [u8; service::ECHO_BODY] {
    let mut header = [0; service::ECHO_BODY];
    let [low, high] = sequence.wrapping_shl(4).to_le_bytes();
    let [pn_low, pn_high] = pn.to_le_bytes();
    let octets = [0x88, 0x40, 0, 0]
        .into_iter()
        .chain(to)
        .chain(from)
        .chain(to)
        .chain([low, high, 0, 0, pn_low, pn_high, 0, 0x20, 0, 0, 0, 0]);
    for (cell, octet) in header.iter_mut().zip(octets) {
        *cell = octet;
    }
    header
}

/// Each frame of the peer's back to it, out of the buffer that it came in.
pub(super) async fn relay(
    sender: &mut Sender<'_, '_>,
    access: &mut OpenMac,
    timer: &(impl Timer + SettleCounter),
    own: &mut Own<'_>,
    request: service::Relay,
) -> Result<RelayCounts, Failure> {
    install_key(access, own.peer)?;
    let mut counts = RelayCounts::default();
    let end = timer
        .now()
        .checked_add(Duration::from_millis(request.millis))
        .ok_or((super::phase::RING, 20))?;
    while counts.came < request.frames && timer.now() < end {
        let Some(mut handle) = own.frame(timer, &mut counts.ring) else {
            wait_micros(timer, 50).await;
            continue;
        };
        counts.came = counts.came.saturating_add(1);
        if own.state(&handle) != 0 {
            counts.refused = counts.refused.saturating_add(1);
            own.give(handle);
            continue;
        }
        let number = counts.came;
        let new = header(own.peer, own.station, number, number);
        // The whole buffer above the floor: the engine's span ends with the frame.
        handle = whole(&own.arena, handle);
        let octets = own.arena.bytes_mut(&mut handle);
        for (cell, octet) in octets.iter_mut().zip(new) {
            *cell = octet;
        }
        if let (RelayedBody::OneOctetChanged, Some(cell)) = (request.body, octets.get_mut(700)) {
            *cell ^= 0x01;
        }
        for cell in octets.iter_mut().skip(service::ECHO_OCTETS).take(TAIL) {
            *cell = match request.behind {
                Behind::Zeroed => 0,
                Behind::Garbage => 0xdd,
            };
        }
        let (ended, handle, same) = sender
            .from_where_it_lies(
                access,
                timer,
                (own.arena, handle),
                (service::ECHO_OCTETS, request.rate, number),
            )
            .await?;
        own.give(handle);
        let cell = match ended {
            service::FrameEnd::Acknowledged => &mut counts.acknowledged,
            _ => &mut counts.otherwise,
        };
        *cell = cell.saturating_add(1);
        counts.entries_other = counts.entries_other.saturating_add(u16::from(!same));
    }
    remove_key(access);
    Ok(counts)
}

/// `handle` with its whole buffer above the floor as its span.
fn whole(arena: &Arena<SenderRx, BYTES>, handle: Received) -> Received {
    let (index, _address) = arena.lend(handle);
    #[expect(unsafe_code, reason = "MEASURE: a held buffer, its span made whole")]
    // SAFETY: the receive engine let the buffer go at the exchange, and the address was
    // published nowhere since.
    let released = unsafe {
        oer_portable_memory_dma::arena::Released::assume(
            index,
            oer_portable_memory_dma::arena::Span::FULL,
        )
    };
    arena.reclaim(released)
}

/// Sealed frames to the peer, one at a time, each awaited back and compared.
pub(super) async fn echo(
    sender: &mut Sender<'_, '_>,
    access: &mut OpenMac,
    timer: &(impl Timer + SettleCounter),
    own: &mut Own<'_>,
    request: service::Echo,
) -> Result<EchoCounts, Failure> {
    install_key(access, own.peer)?;
    let mut counts = EchoCounts::default();
    for number in 1..=request.frames {
        let header = header(own.peer, own.station, number, number);
        let ended = sender
            .sealed(
                access,
                timer,
                (service::ECHO_OCTETS, request.rate),
                |offset| {
                    header
                        .get(offset)
                        .copied()
                        .unwrap_or_else(|| service::echo_octet(number, offset))
                },
            )
            .await?;
        if ended == service::FrameEnd::Acknowledged {
            counts.acknowledged = counts.acknowledged.saturating_add(1);
        }
        let end = timer
            .now()
            .checked_add(Duration::from_millis(BACK_MS))
            .ok_or((super::phase::RING, 21))?;
        let mut waiting = true;
        while waiting && timer.now() < end {
            let Some(handle) = own.frame(timer, &mut counts.ring) else {
                wait_micros(timer, 50).await;
                continue;
            };
            waiting = !compared(own, &handle, number, &mut counts);
            own.give(handle);
        }
    }
    remove_key(access);
    Ok(counts)
}

/// Whether `handle` holds the frame `number`, counted.
fn compared(own: &Own<'_>, handle: &Received, number: u16, counts: &mut EchoCounts) -> bool {
    let frame = own.arena.bytes(handle);
    let state = own.state(handle);
    counts.written = u16::try_from(frame.len()).unwrap_or(u16::MAX);
    let mut other = 0_u32;
    let mut first = None;
    for offset in service::ECHO_BODY..service::ECHO_OCTETS {
        let sent = service::echo_octet(number, offset);
        let found = frame.get(offset).copied().unwrap_or(!sent);
        if found != sent {
            other = other.saturating_add(1);
            if first.is_none() {
                first = Some(OtherOctet {
                    frame: number,
                    offset: u16::try_from(offset).unwrap_or(u16::MAX),
                    sent,
                    found,
                });
            }
        }
    }
    if state == 0
        && frame.get(service::ECHO_BODY..service::ECHO_BODY + 2) != Some(&number.to_le_bytes()[..])
        && other > 700
    {
        // Another number's body.
        counts.stale = counts.stale.saturating_add(1);
        return false;
    }
    counts.back = counts.back.saturating_add(1);
    if state != 0 {
        counts.states_other = counts.states_other.saturating_add(1);
        counts.last_state = state;
    }
    if other != 0 {
        counts.bodies_other = counts.bodies_other.saturating_add(1);
        counts.octets_other = counts.octets_other.saturating_add(other);
        if counts.first_other.is_none() {
            counts.first_other = first;
        }
    }
    true
}

/// MEASURE (`tasks/750`, G): a group key laid as asked, its entry read back.
pub(super) fn group_key(access: &mut OpenMac, request: service::GroupKey) -> service::GroupKeyIs {
    use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::{
        MacCcmpKeyIdentity, MacKeyInstallOutcome, MacSppMode,
    };
    let mut hal = access.wifi_mac_hal();
    let (service::GroupKey::Install { entry, .. } | service::GroupKey::Clear { entry }) = request;
    // Of the station's group places alone.
    if entry > 1 {
        return service::GroupKeyIs::Rejected;
    }
    hal.clear_ccmp_entry(entry.into());
    let words = [0, 4].map(|word| 0x2010_5800 + 0x28 * usize::from(entry) + word);
    #[expect(unsafe_code, reason = "MEASURE: the entry's words, read whole")]
    // SAFETY: readable words of `WIFI_MAC`, whose clock is on while the run is up; a volatile read
    // of them changes nothing.
    let read =
        |address| unsafe { core::ptr::with_exposed_provenance::<u32>(address).read_volatile() };
    if let service::GroupKey::Install {
        key_id,
        key,
        address,
        ..
    } = request
    {
        let outcome = hal.install_station_ccmp_entry(
            entry.into(),
            MacCcmpKeyIdentity::Group { key_id },
            &key,
            MacSppMode::Unauthenticated,
        );
        let MacKeyInstallOutcome::Installed = outcome else {
            return service::GroupKeyIs::Rejected;
        };
        // The installation lays the broadcast address; the one asked for goes over it.
        let [a, b, c, d, e, f] = address;
        let high = read(words[1]) & !0xffff | u32::from(u16::from_le_bytes([e, f]));
        for (address, value) in words
            .into_iter()
            .zip([u32::from_le_bytes([a, b, c, d]), high])
        {
            #[expect(unsafe_code, reason = "MEASURE: another address in the entry")]
            // SAFETY: a plain word of the entry, which the radio level's one task alone writes; no
            // frame is on the way between the two rows of a table.
            unsafe {
                core::ptr::with_exposed_provenance_mut::<u32>(address).write_volatile(value);
            }
        }
    }
    service::GroupKeyIs::Words([read(words[0]), read(words[1]), read(0x2010_4814)])
}

/// MEASURE (`tasks/750`, G): the peer's protected group frames, as the MAC left them.
pub(super) async fn hear(
    timer: &(impl Timer + SettleCounter),
    own: &mut Own<'_>,
    request: service::Hear,
) -> service::HeardCounts {
    let mut counts = service::HeardCounts::default();
    let began = timer.now();
    let end = began.checked_add(Duration::from_millis(request.millis));
    while end.is_some_and(|end| timer.now() < end) {
        let Some(handle) = own.take(timer, &mut counts.ring) else {
            wait_micros(timer, 50).await;
            continue;
        };
        let frame = own.arena.bytes(&handle);
        if frame.get(..2) == Some(&[0x08, 0x42])
            && frame.get(4..10) == Some(&[0xff; 6])
            && frame.get(10..16) == Some(&own.peer[..])
        {
            let state = own.state(&handle);
            let clear = frame.get(32..40) == Some(&service::GROUP_BODY[..]);
            let (all, well) = if clear {
                (&mut counts.opened, &mut counts.opened_well)
            } else {
                (&mut counts.closed, &mut counts.closed_well)
            };
            *all = all.saturating_add(1);
            if state == 0 {
                *well = well.saturating_add(1);
            } else {
                counts.state = state;
            }
        } else {
            counts.ring.foreign = counts.ring.foreign.saturating_add(1);
        }
        own.give(handle);
    }
    counts
}

/// MEASURE (`tasks/750`): the HE state asked for, then the MAC's words.
pub(super) fn he(access: &mut OpenMac, request: service::HeAsk) -> service::HeWords {
    use oer_ip_espressif_wifi_mac_block::{
        MacAssociationId, MacHeAssociation, MacHeBssColor, MacHeDefaultPacketExtension,
        MacHePacketPadding, MacHePeerConfig, MacMinimumMpduStartSpacing,
        registers::{
            dictionaries::TriggerBasedTid,
            ersu_and_vht_control::AutoAckAllowErsu,
            multi_bssid_control::{BssColorEnable, PartialBssColorEnable},
        },
    };
    use oer_portable_values_bounded::{Index, bits::U32};
    let mut hal = access.wifi_mac_hal();
    match request {
        service::HeAsk::Read => {}
        service::HeAsk::Install { aid, bssid } => {
            let color = MacHeBssColor::from_bits(U32::constant::<0x15>());
            hal.configure_station_receive_policy(bssid);
            hal.connect_he_bss(
                color,
                BssColorEnable::Enabled,
                PartialBssColorEnable::Disabled,
            );
            if let Some(association_id) = MacAssociationId::new(U32::field::<0>(u32::from(aid))) {
                hal.install_he_association(MacHeAssociation {
                    peer: MacHePeerConfig {
                        packet_padding: MacHePacketPadding::Us16,
                        default_packet_extension: MacHeDefaultPacketExtension::Us16,
                        bss_color: color,
                        bss_color_enabled: BssColorEnable::Enabled,
                        partial_bss_color: PartialBssColorEnable::Disabled,
                        max_co_hosted_bssid_indicator: None,
                        extended_range_single_user: AutoAckAllowErsu::Allowed,
                    },
                    association_id,
                    minimum_mpdu_start_spacing: MacMinimumMpduStartSpacing::code(
                        U32::constant::<5>(),
                    ),
                });
            }
        }
        service::HeAsk::Remove => hal.clear_he_association(),
        service::HeAsk::Forget => {
            #[expect(
                unsafe_code,
                reason = "MEASURE: no operation of the MAC's clears the identifier"
            )]
            // SAFETY: two plain words of `WIFI_MAC`, whose clock is on while the run
            // is up; the radio level's one task alone changes them, and the bits
            // beside the identifier keep what they held.
            unsafe {
                let high = core::ptr::with_exposed_provenance_mut::<u32>(0x2010_4004);
                high.write_volatile(high.read_volatile() & !0x07ff_0000);
                let own = core::ptr::with_exposed_provenance_mut::<u32>(0x2010_4038);
                own.write_volatile(own.read_volatile() & !0x0000_07ff);
            }
        }
        service::HeAsk::Join { bssid } => hal.configure_station_receive_policy(bssid),
        service::HeAsk::Started => {
            // SAFETY of each below: a plain word of `WIFI_MAC`, whose clock is on while the run is
            // up; the radio level's one task alone changes it, and each value is what the MAC's
            // own start leaves there. The first keeps the BSSID's two octets and its check.
            #[expect(unsafe_code, reason = "MEASURE: what a leave would write")]
            // SAFETY: as above.
            let held =
                unsafe { core::ptr::with_exposed_provenance::<u32>(0x2010_4004).read_volatile() };
            for (offset, value) in [
                (0x004, held & !0x3fff_0000),
                (0x020, 0x1801_fe00),
                (0x038, 0x007f_e800),
                (0xc7c, 0x1082_3c00),
                (0xc80, 0x3801_0be0),
                (0xc90, 0),
                (0xdb8, 0),
            ] {
                #[expect(unsafe_code, reason = "MEASURE: what a leave would write")]
                // SAFETY: as above.
                unsafe {
                    core::ptr::with_exposed_provenance_mut::<u32>(0x2010_4000 + offset)
                        .write_volatile(value);
                }
            }
        }
        service::HeAsk::Known => {
            for (offset, value) in [
                (0xc7c, 0x1082_3c00),
                (0xc80, 0x3801_0be0),
                (0xc90, 0),
                (0xdb8, 0),
            ] {
                #[expect(unsafe_code, reason = "MEASURE: what a leave would write")]
                // SAFETY: a plain word of `WIFI_MAC`, whose clock is on while the run is
                // up; the radio level's one task alone changes it, and each value is what
                // the MAC's own start leaves there.
                unsafe {
                    core::ptr::with_exposed_provenance_mut::<u32>(0x2010_4000 + offset)
                        .write_volatile(value);
                }
            }
        }
        service::HeAsk::Tid(tid) => {
            if let Ok(tid) = Index::new(usize::from(tid)) {
                hal.set_he_trigger_based_tid(tid, TriggerBasedTid::Enabled);
            }
        }
    }
    let sent = hal.transmit_statistics_snapshot();
    #[expect(
        unsafe_code,
        reason = "MEASURE: the words are read whole, as the hardware holds them"
    )]
    // SAFETY: each is a readable word of `WIFI_MAC`, whose clock is on while the
    // run is up; a volatile read of it changes nothing.
    let word = |offset: usize| unsafe {
        core::ptr::with_exposed_provenance::<u32>(0x2010_4000 + offset).read_volatile()
    };
    service::HeWords {
        counts: [0x39c, 0x3a0, 0x3a4, 0x3a8].map(word),
        last: [0x4f4, 0x4f8, 0x4fc, 0x500].map(word),
        state: [
            0x020, 0xc78, 0xc7c, 0xc80, 0xc90, 0xc94, 0xdb8, 0xdbc, 0x004, 0x038, 0x03c, 0xc84,
        ]
        .map(word),
        tx_cts: sent.tx_cts,
        track: sent.track,
        trcts: sent.trcts,
    }
}
