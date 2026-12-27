//! MEASURE: the HE state of a board, asked for; then the MAC's words.

use oer_hil_services_radio_pair as service;
use oer_ip_espressif_wifi_mac_block::{
    MacAssociationId, MacHeAssociation, MacHeBssColor, MacHeDefaultPacketExtension,
    MacHePacketPadding, MacHePacketPaddings, MacHePeerConfig, MacMinimumMpduStartSpacing,
    registers::{
        dictionaries::TriggerBasedTid,
        ersu_and_vht_control::AutoAckAllowErsu,
        multi_bssid_control::{BssColorEnable, PartialBssColorEnable},
    },
};
use oer_portable_values_bounded::{Index, bits::U32};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::{mac::WifiMacHal, registers::MacPlacement};

pub(crate) fn he<M: MacPlacement>(
    hal: &mut WifiMacHal<'_, M>,
    request: service::HeAsk,
) -> service::HeWords {
    match request {
        service::HeAsk::Read => {}
        service::HeAsk::Install {
            aid,
            bssid,
            paddings,
        } => {
            let color = MacHeBssColor::from_bits(U32::constant::<0x15>());
            hal.configure_station_receive_policy(bssid);
            hal.connect_he_bss(
                color,
                BssColorEnable::Enabled,
                PartialBssColorEnable::Disabled,
            );
            let [bpsk, qpsk, qam16, qam64, qam256] = paddings.map(|padding| match padding {
                0 => MacHePacketPadding::None,
                1 => MacHePacketPadding::Us8,
                _ => MacHePacketPadding::Us16,
            });
            hal.install_he_association(MacHeAssociation {
                peer: MacHePeerConfig {
                    packet_padding: MacHePacketPaddings {
                        bpsk,
                        qpsk,
                        qam16,
                        qam64,
                        qam256,
                    },
                    default_packet_extension: MacHeDefaultPacketExtension::Us16,
                    bss_color: color,
                    bss_color_enabled: BssColorEnable::Enabled,
                    partial_bss_color: PartialBssColorEnable::Disabled,
                    max_co_hosted_bssid_indicator: None,
                    extended_range_single_user: AutoAckAllowErsu::Allowed,
                },
                association_id: MacAssociationId::at(Index::<2007>::residue(
                    usize::from(aid).wrapping_sub(1),
                )),
                minimum_mpdu_start_spacing: MacMinimumMpduStartSpacing::code(U32::constant::<5>()),
            });
        }
        service::HeAsk::Join { bssid } => hal.configure_station_receive_policy(bssid),
        service::HeAsk::Leave => hal.clear_he_association(),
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
    // SAFETY: each is a readable word of `WIFI_MAC`, whose clock is on while the run is up; a
    // volatile read of it changes nothing.
    let word = |offset: usize| unsafe {
        core::ptr::with_exposed_provenance::<u32>(0x2010_4000_usize.wrapping_add(offset))
            .read_volatile()
    };
    service::HeWords {
        counts: [0x39c, 0x3a0, 0x3a4, 0x3a8].map(word),
        state: [
            0x020, 0xc78, 0xc7c, 0xc80, 0xc90, 0xc94, 0xdb8, 0xdbc, 0x004, 0x038, 0x03c, 0xc84,
        ]
        .map(word),
        more: [0x0a0, 0x1368, 0x13e4, 0x1460, 0x14dc].map(word),
        tx_cts: sent.tx_cts,
        track: sent.track,
        trcts: sent.trcts,
    }
}
