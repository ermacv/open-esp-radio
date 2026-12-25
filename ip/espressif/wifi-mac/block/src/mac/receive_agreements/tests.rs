//! The receive agreements' two banks. The whole words are what the vendor's functions store for the
//! same arguments.

use oer_portable_machine_model::Read;
use oer_portable_values_bounded::{Index, bits::U32};

use super::{MacInternalTxBlockAck, MacRxAgreement, MacRxAgreementIndex, MacRxAgreementWindow};
use crate::mac::tests::{Registers, read_answered, same, same_answered, stored};
use crate::registers::{
    dictionaries::Interface, rx_block_ack_agreement_update::ExtraSoftapReadbackLatch,
};

const PEER: [u8; 6] = [0x81, 0x92, 0xa3, 0xb4, 0xc5, 0xd6];

fn window<const WINDOW: u32>() -> MacRxAgreementWindow {
    MacRxAgreementWindow::new(U32::constant::<WINDOW>()).expect("not zero")
}

/// The peer's head and tail, of [`PEER`].
const HEAD: u32 = 0xb4a3_9281;
const TAIL: u16 = 0xd6c5;

#[test]
fn a_window_is_not_zero() {
    assert!(MacRxAgreementWindow::new(U32::ZERO).is_none());
}

/// The bank lies in reverse: the vendor's entry is seven less its element, and its update bit is
/// its number's.
#[test]
fn each_entry_is_written_in_its_own_place() {
    for number in 0..8_usize {
        same(
            |mac| {
                mac.program_rx_block_ack_entry(
                    Index::new(number).unwrap(),
                    Interface::AccessPoint,
                    PEER,
                    U32::constant::<9>(),
                    U32::constant::<0xabc>(),
                    window::<0x55>(),
                );
            },
            |mac| {
                let at = Index::new(7 - number).unwrap();
                let block = &mut mac.block_ack;
                block.modify_rx_block_ack_entry_peer_head(at, |w| {
                    w.set_peer_address_head(HEAD);
                });
                block.modify_rx_block_ack_entry_peer_tail_and_policy(at, |w| {
                    w.set_peer_address_tail(TAIL)
                        .set_interface(Interface::AccessPoint)
                        .set_window(U32::constant::<0x55>())
                        .set_bits_25_31_opaque(U32::ZERO);
                });
                block.modify_rx_block_ack_entry_start_sequence_load(at, |w| {
                    w.set_sequence(U32::constant::<0xabc>());
                });
                block.modify_rx_block_ack_entry_control(at, |w| {
                    w.clear_valid();
                });
                block.modify_rx_block_ack_entry_bitmap_low_load(at, |w| {
                    w.set_bitmap(0);
                });
                block.modify_rx_block_ack_entry_bitmap_high_load(at, |w| {
                    w.set_bitmap(0);
                });
                block.modify_rx_block_ack_agreement_update(|w| {
                    let update = w.ordinary_entry_update();
                    w.set_ordinary_entry_update(update | [1, 2, 4, 8, 16, 32, 64, 128][number]);
                });
                block.modify_rx_block_ack_entry_control(at, |w| {
                    w.set_enable()
                        .set_bits_1_11_opaque(U32::ZERO)
                        .set_tid(U32::constant::<9>())
                        .set_bits_16_29_opaque(U32::ZERO)
                        .set_write()
                        .set_valid();
                });
            },
        );
    }
}

/// Over zeros and over ones, with numbers that reach each field's last bit.
#[test]
fn an_added_agreement_s_words_are_the_vendor_s() {
    assert_eq!(
        stored(0, |mac| mac.program_rx_block_ack_entry(
            Index::constant::<6>(),
            Interface::Station,
            PEER,
            U32::constant::<7>(),
            U32::constant::<0xabc>(),
            window::<0x55>(),
        )),
        [HEAD, 0x0154_d6c5, 0xabc, 0, 0, 0, 0x40, 0xc000_7001]
    );
    assert_eq!(
        stored(u32::MAX, |mac| mac.program_rx_block_ack_entry(
            Index::constant::<1>(),
            Interface::AccessPoint,
            PEER,
            U32::constant::<8>(),
            U32::constant::<0xfff>(),
            window::<0x7f>(),
        )),
        [
            HEAD,
            0x01fd_d6c5,
            u32::MAX,
            0x7fff_ffff,
            0,
            0,
            u32::MAX,
            0xc000_8001,
        ]
    );
}

#[test]
fn an_ended_agreement_leaves_its_control_word_zero() {
    assert_eq!(
        stored(u32::MAX, |mac| mac
            .delete_rx_block_ack_entry(Index::constant::<1>())),
        [0x7fff_ffff, 0, 0, u32::MAX, 0]
    );
    for number in 0..8_usize {
        same(
            |mac| mac.delete_rx_block_ack_entry(Index::new(number).unwrap()),
            |mac| {
                let at = Index::new(7 - number).unwrap();
                let block = &mut mac.block_ack;
                block.modify_rx_block_ack_entry_control(at, |w| {
                    w.clear_valid();
                });
                block.modify_rx_block_ack_entry_bitmap_low_load(at, |w| {
                    w.set_bitmap(0);
                });
                block.modify_rx_block_ack_entry_bitmap_high_load(at, |w| {
                    w.set_bitmap(0);
                });
                block.modify_rx_block_ack_entry_control(at, |w| {
                    w.set_valid();
                });
                block.modify_rx_block_ack_entry_control(at, |w| {
                    w.clear_enable()
                        .set_bits_1_11_opaque(U32::ZERO)
                        .set_tid(U32::ZERO)
                        .set_bits_16_29_opaque(U32::ZERO)
                        .clear_write()
                        .clear_valid();
                });
            },
        );
    }
}

/// The second bank's window names the entry.
fn select(mac: &mut Registers<'_>, entry: u32) {
    mac.block_ack.modify_extra_softap_rx_block_ack_control(|w| {
        w.set_index(U32::new(entry).unwrap());
    });
}

fn latch(mac: &mut Registers<'_>, latch: ExtraSoftapReadbackLatch) {
    mac.block_ack.modify_rx_block_ack_agreement_update(|w| {
        w.set_extra_softap_readback_latch(latch);
    });
}

/// The window's bitmap is zeroed and the entry committed, by a set and a clear.
fn emptied_and_committed(mac: &mut Registers<'_>) {
    emptied(mac);
    committed(mac);
}

fn emptied(mac: &mut Registers<'_>) {
    let block = &mut mac.block_ack;
    block.modify_extra_softap_rx_block_ack_bitmap_low(|w| {
        w.set_bitmap(0);
    });
    block.modify_extra_softap_rx_block_ack_bitmap_high(|w| {
        w.set_bitmap(0);
    });
}

fn committed(mac: &mut Registers<'_>) {
    let block = &mut mac.block_ack;
    block.modify_rx_block_ack_agreement_update(|w| {
        w.set_extra_softap_commit();
    });
    block.modify_rx_block_ack_agreement_update(|w| {
        w.clear_extra_softap_commit();
    });
}

/// The entry of the window is read under the latch.
fn looked_at(mac: &mut Registers<'_>, entry: u32) {
    select(mac, entry);
    latch(mac, ExtraSoftapReadbackLatch::Latched);
    mac.block_ack.read_extra_softap_rx_block_ack_control();
    latch(mac, ExtraSoftapReadbackLatch::Released);
}

#[test]
fn an_agreement_of_the_second_bank_is_staged_committed_and_read_back() {
    for number in 0..8_u32 {
        same(
            |mac| {
                mac.program_extra_softap_rx_block_ack_entry(
                    Index::new(number.try_into().unwrap()).unwrap(),
                    Interface::AccessPoint,
                    PEER,
                    U32::constant::<9>(),
                    U32::constant::<0xabc>(),
                    window::<0x55>(),
                );
            },
            |mac| {
                select(mac, number);
                let block = &mut mac.block_ack;
                block.modify_extra_softap_rx_block_ack_peer_head(|w| {
                    w.set_peer_address_head(HEAD);
                });
                block.modify_extra_softap_rx_block_ack_peer_tail_and_policy(|w| {
                    w.set_peer_address_tail(TAIL)
                        .set_interface(Interface::AccessPoint)
                        .set_window(U32::constant::<0x55>())
                        .set_bits_25_31_opaque(U32::ZERO);
                });
                block.modify_extra_softap_rx_block_ack_start_sequence(|w| {
                    w.set_sequence(U32::constant::<0xabc>());
                });
                emptied(mac);
                mac.block_ack.modify_extra_softap_rx_block_ack_control(|w| {
                    w.set_enable()
                        .set_bits_1_4_opaque(U32::ZERO)
                        .set_index(U32::new(number).unwrap())
                        .set_bits_10_11_opaque(U32::ZERO)
                        .set_tid(U32::constant::<9>())
                        .set_bits_16_29_opaque(U32::ZERO)
                        .set_write()
                        .set_valid();
                });
                committed(mac);
                latch(mac, ExtraSoftapReadbackLatch::Latched);
                let block = &mac.block_ack;
                block.read_extra_softap_rx_block_ack_peer_tail_and_policy();
                block.read_extra_softap_rx_block_ack_peer_head();
                block.read_extra_softap_rx_block_ack_start_sequence();
                block.read_extra_softap_rx_block_ack_peer_tail_and_policy();
                block.read_extra_softap_rx_block_ack_control();
                latch(mac, ExtraSoftapReadbackLatch::Released);
            },
        );
    }
    assert_eq!(
        stored(0, |mac| mac.program_extra_softap_rx_block_ack_entry(
            Index::constant::<6>(),
            Interface::AccessPoint,
            PEER,
            U32::constant::<7>(),
            U32::constant::<0xabc>(),
            window::<0x55>(),
        )),
        [
            0xc0,
            HEAD,
            0x0155_d6c5,
            0xabc,
            0,
            0,
            0xc000_70c1,
            0x100,
            0,
            0x200,
            0,
        ]
    );
}

#[test]
fn an_agreement_of_the_second_bank_moves_its_window() {
    let moved = |mac: &mut Registers<'_>| {
        mac.reset_extra_softap_rx_block_ack_window(
            Index::constant::<1>(),
            U32::constant::<1>(),
            window::<0x2a>(),
        );
    };
    same(moved, |mac| {
        looked_at(mac, 1);
        let block = &mut mac.block_ack;
        block.modify_extra_softap_rx_block_ack_start_sequence(|w| {
            w.set_sequence(U32::constant::<1>());
        });
        block.modify_extra_softap_rx_block_ack_peer_tail_and_policy(|w| {
            w.set_window(U32::constant::<0x2a>());
        });
        emptied_and_committed(mac);
    });
    assert_eq!(
        stored(u32::MAX, moved),
        [
            0xffff_fc3f,
            u32::MAX,
            0xffff_fdff,
            0xffff_f001,
            0xfeab_ffff,
            0,
            0,
            0xffff_fdff,
            0xffff_fcff,
        ]
    );
}

#[test]
fn an_agreement_of_the_second_bank_ends() {
    for number in 0..8_u32 {
        same(
            |mac| {
                mac.delete_extra_softap_rx_block_ack_entry(
                    Index::new(number.try_into().unwrap()).unwrap(),
                );
            },
            |mac| {
                looked_at(mac, number);
                mac.block_ack.modify_extra_softap_rx_block_ack_control(|w| {
                    w.clear_valid();
                });
                emptied_and_committed(mac);
            },
        );
    }
    assert_eq!(
        stored(u32::MAX, |mac| mac
            .delete_extra_softap_rx_block_ack_entry(Index::constant::<1>())),
        [
            0xffff_fc3f,
            u32::MAX,
            0xffff_fdff,
            0x7fff_fc3f,
            0,
            0,
            0xffff_fdff,
            0xffff_fcff,
        ]
    );
}

/// Each word answers with a number of its own.
fn numbered(read: &Read) -> u32 {
    read.offset.get().wrapping_mul(0x0123_4567)
}

/// Each value of an entry is of its own word, in each of the eight.
#[test]
fn an_entry_is_read_as_its_words_say_it() {
    for number in 0..8_usize {
        let entry = MacRxAgreementIndex::new(number).unwrap();
        let said = read_answered(numbered, |mac| {
            let at = Index::new(7 - number).unwrap();
            let block = &mac.block_ack;
            let control = block.read_rx_block_ack_entry_control(at);
            let [a, b, c, d] = block
                .read_rx_block_ack_entry_peer_head(at)
                .peer_address_head()
                .to_le_bytes();
            let tail = block.read_rx_block_ack_entry_peer_tail_and_policy(at);
            let [e, f] = tail.peer_address_tail().to_le_bytes();
            let joined = |low: u32, high: u32| u64::from(high) << 32 | u64::from(low);
            MacRxAgreement {
                enabled: control.enable(),
                tid: control.tid(),
                peer: [a, b, c, d, e, f],
                interface: tail.interface(),
                window: tail.window(),
                current_sequence: block
                    .read_rx_block_ack_entry_current_sequence(at)
                    .sequence(),
                loaded_start_sequence: block
                    .read_rx_block_ack_entry_start_sequence_load(at)
                    .sequence(),
                bitmap_status: joined(
                    block.read_rx_block_ack_entry_bitmap_low_status(at).bitmap(),
                    block
                        .read_rx_block_ack_entry_bitmap_high_status(at)
                        .bitmap(),
                ),
                bitmap_load: joined(
                    block.read_rx_block_ack_entry_bitmap_low_load(at).bitmap(),
                    block.read_rx_block_ack_entry_bitmap_high_load(at).bitmap(),
                ),
            }
        });
        assert_eq!(
            read_answered(numbered, |mac| mac.rx_block_ack_entry_snapshot(entry)),
            said
        );
    }
}

/// The MAC's own Block Ack is three words, each read once, and nothing is written.
#[test]
fn the_mac_s_own_block_ack_is_of_three_words() {
    fn answer(read: &Read) -> u32 {
        numbered(read)
    }
    let said = read_answered(answer, |mac| {
        let block = &mac.internal_tx_block_ack;
        let control = block.read_control_sequence();
        MacInternalTxBlockAck {
            bitmap: u64::from(block.read_bitmap_high().bitmap()) << 32
                | u64::from(block.read_bitmap_low().bitmap()),
            fragment_number: control.fragment_number(),
            starting_sequence: control.starting_sequence(),
            tid: control.tid(),
        }
    });
    assert_eq!(
        read_answered(answer, |mac| mac.internal_tx_block_ack_snapshot()),
        said
    );
    same_answered(
        answer,
        |mac| {
            let _ = mac.internal_tx_block_ack_snapshot();
        },
        |mac| {
            let block = &mac.internal_tx_block_ack;
            block.read_control_sequence();
            block.read_bitmap_low();
            block.read_bitmap_high();
        },
    );
}
