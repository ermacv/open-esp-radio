//! MEASURE: G of `tasks/750`: which of two group keys the MAC takes, and by what of the frame. Both
//! boards run the image that sends; the host seals each frame.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    self as service, FrameAwaits, FrameCipher, FrameSent, GroupKey, GroupKeyIs, HeAsk, Hear, Heard,
    SendFrame,
};
use oer_portable_crypto_software_aes::SoftwareAes128;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_cipher::ccmp_mpdu::CcmpAssociation;
use oer_protocols_ieee80211_wire::security::Spp;

use crate::relay::both;
use crate::trigger::{he, state};
use crate::{RECEIVER, SENDER, STEP, keep};

type Table = Vec<serde_json::Value>;

const FIRST: [u8; 16] = *b"the-first-group-";
const SECOND: [u8; 16] = *b"another-group-ke";
const TIMES: u16 = 50;
const GAP_MICROS: u32 = 2_000;
const HEAR_MS: u32 = 400;
/// Of no board here.
const NOBODY: [u8; 6] = [0x02, 0x6f, 0x65, 0x72, 0x00, 0x02];

/// A Data frame of the access point `bssid` to the group, sealed under `key` as `key_id` (IEEE Std
/// 802.11-2020, 9.3.2.1 and 12.5.3.2), packet number `number`.
fn frame(bssid: [u8; 6], key_id: u8, key: [u8; 16], number: u8) -> Vec<u8> {
    let mut frame = vec![0x08, 0x42, 0, 0];
    frame.extend([0xff; 6]);
    frame.extend(bssid);
    frame.extend(bssid);
    frame.extend([0, 0]);
    frame.extend([number, 0, 0, 0x20 | key_id << 6, 0, 0, 0, 0]);
    frame.extend(service::GROUP_BODY);
    frame.extend((0..32).map(|octet: u8| octet ^ 0x33));
    frame.extend([0; 8]);
    CcmpAssociation::new(Spp::NotNegotiated)
        .seal(&mut SoftwareAes128, &Ccmp128Key::new(&key), &mut frame)
        .expect("the host seals its own frame");
    frame
}

struct Bench {
    b: [u8; 6],
    number: u8,
}

impl Bench {
    /// The entries of the two places, each with a Key ID, its key and its address.
    fn lay(
        &self,
        cx: &mut Cx<'_>,
        table: &mut Table,
        entries: [Option<(u8, [u8; 16], [u8; 6])>; 2],
    ) -> Result<(), Failure> {
        for (entry, holds) in (0..).zip(entries) {
            let request = match holds {
                None => GroupKey::Clear { entry },
                Some((key_id, key, address)) => GroupKey::Install {
                    entry,
                    key_id,
                    key,
                    address,
                },
            };
            let is = cx.device(RECEIVER)?.call(request, STEP)?;
            let GroupKeyIs::Words(words) = is else {
                return Err(Failure::Fail(format!("{request:?}: {is:?}")));
            };
            let words = words.map(|word| format!("{word:08x}"));
            let line = serde_json::json!({ "entry": entry, "words": words });
            println!("{line}");
            table.push(line);
        }
        Ok(())
    }

    fn row(
        &mut self,
        cx: &mut Cx<'_>,
        table: &mut Table,
        name: String,
        key_id: u8,
        key: [u8; 16],
    ) -> Result<(), Failure> {
        self.number += 1;
        let octets = frame(self.b, key_id, key, self.number);
        let posted = cx.device(RECEIVER)?.post(Hear { millis: HEAR_MS })?;
        std::thread::sleep(std::time::Duration::from_millis(60));
        let sent: FrameSent = cx.device(SENDER)?.call(
            SendFrame {
                octets: octets.iter().copied().collect(),
                cipher: FrameCipher::AsItIs,
                awaits: FrameAwaits::Nothing,
                before: Default::default(),
                times: TIMES,
                gap_micros: GAP_MICROS,
            },
            STEP,
        )?;
        let heard: Heard = cx.device(RECEIVER)?.wait(posted, STEP)?;
        let line = serde_json::json!({ "row": name, "sent": format!("{sent:?}"), "heard": heard });
        println!("{line}");
        table.push(line);
        Ok(())
    }

    fn rows(
        &mut self,
        cx: &mut Cx<'_>,
        table: &mut Table,
        when: &str,
        rows: &[(&str, u8, [u8; 16])],
    ) -> Result<(), Failure> {
        for (name, key_id, key) in rows {
            self.row(cx, table, format!("{when}: {name}"), *key_id, *key)?;
        }
        Ok(())
    }
}

fn boot(cx: &mut Cx<'_>, table: &mut Table) -> Result<(), Failure> {
    let (_, b) = both(cx)?;
    let words = he(cx, HeAsk::Join { bssid: b })?;
    state(table, "joined", words);
    let mut bench = Bench { b, number: 0 };
    let own = [
        ("Key ID 1, its key", 1, FIRST),
        ("Key ID 2, its key", 2, SECOND),
    ];
    let others = [
        ("Key ID 1, the key of 2", 1, SECOND),
        ("Key ID 2, the key of 1", 2, FIRST),
        ("Key ID 3, the key of 1", 3, FIRST),
        ("Key ID 0, the key of 1", 0, FIRST),
    ];
    bench.lay(cx, table, [None, None])?;
    bench.rows(cx, table, "no key", &own)?;
    for (form, address) in [
        ("the BSSID", b),
        ("broadcast", [0xff; 6]),
        ("nobody's", NOBODY),
    ] {
        let (first, second) = (Some((1, FIRST, address)), Some((2, SECOND, address)));
        bench.lay(cx, table, [first, second])?;
        bench.rows(cx, table, form, &own)?;
        bench.rows(cx, table, form, &others)?;
        bench.lay(cx, table, [second, first])?;
        bench.rows(cx, table, &format!("{form}, exchanged"), &own)?;
        bench.lay(cx, table, [None, second])?;
        bench.rows(cx, table, &format!("{form}, 1 erased"), &own)?;
    }
    Ok(())
}

pub(crate) fn group(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Vec::new();
    let mut run = || {
        for _boot in 0..2 {
            boot(cx, &mut table)?;
        }
        Ok(())
    };
    let ended = run();
    keep(cx, RECEIVER, "group", &table);
    ended
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_frame_names_its_key_and_opens_under_it_alone() {
        let sealed = frame([2; 6], 2, SECOND, 7);
        assert_eq!(sealed.len(), 24 + 8 + 8 + 32 + 8);
        assert_eq!(sealed[27] >> 6, 2);
        assert_ne!(sealed[32..40], service::GROUP_BODY);
        let open = |key: [u8; 16]| {
            let mut frame = sealed.clone();
            CcmpAssociation::new(Spp::NotNegotiated)
                .open(&mut SoftwareAes128, &Ccmp128Key::new(&key), &mut frame)
                .is_ok()
                && frame[32..40] == service::GROUP_BODY
        };
        assert!(open(SECOND));
        assert!(!open(FIRST));
    }
}
