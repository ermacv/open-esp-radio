//! The count over frames made here, as the octets of a file.

use crate::farewells::{Farewell, Receiver, farewells, farewells_again, receivers};
use crate::group_keys;
use std::time::Duration;

use oer_portable_values_power::Dbm;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_wire::phy::{LegacyRate, PhyRate};
use oer_protocols_ieee80211_wire::security::overriding::RsnVariant;

use crate::{
    Count, End, Listened, Overlap, Rate, Rates, Refusal, Request, Response, Row, Station, Touch,
    Way, Ways, Wide, Widening, block_acks, joining, judge, levels, radiotap, sent_by,
};
use crate::{Sleep, Told, Untold, Waits, Went, beacons_late, behind_the_beat, open_ends, told};

const SENDER: [u8; 6] = [2, 0, 0, 0, 0, 1];
const RECEIVER: [u8; 6] = [2, 0, 0, 0, 0, 2];
const STRANGER: [u8; 6] = [2, 0, 0, 0, 0, 9];

/// A file of records, each a millisecond after the one before it.
struct File {
    octets: Vec<u8>,
    at: Duration,
}

/// How a frame came.
#[derive(Clone, Copy)]
enum Ppdu {
    /// At 6 Mb/s.
    Alone,
    /// At HT 40 MHz MCS 7 with the short guard interval, in this A-MPDU.
    In(u32),
    /// The same, at this microsecond of the radio's clock.
    At(u32, u64),
}

impl File {
    fn new() -> Self {
        // Little endian, microseconds, version 2.4, link type 127.
        let mut octets = vec![0xd4, 0xc3, 0xb2, 0xa1, 2, 0, 4, 0];
        octets.extend([0; 8]);
        octets.extend(65_535_u32.to_le_bytes());
        octets.extend(127_u32.to_le_bytes());
        Self {
            octets,
            at: Duration::from_secs(100),
        }
    }

    /// `frame` as it came, `more` octets of it not kept.
    fn heard(mut self, ppdu: Ppdu, frame: &[u8], more: u32) -> Self {
        let mut kept = match ppdu {
            // Flags, with the FCS at the end, and the rate of 6 Mb/s.
            Ppdu::Alone => {
                let mut header = vec![0, 0, 10, 0];
                header.extend(0b110_u32.to_le_bytes());
                header.extend([0x10, 12]);
                header
            }
            // Flags, MCS and the A-MPDU's number, which stands on four octets, behind a second
            // present word.
            Ppdu::In(number) => {
                let mut header = vec![0, 0, 24, 0];
                header.extend((1_u32 << 31 | 1 << 1 | 1 << 19 | 1 << 20).to_le_bytes());
                header.extend([0; 4]);
                header.extend([0x10, 0b111, 0b101, 7]);
                header.extend(number.to_le_bytes());
                header.extend([0; 4]);
                header
            }
            Ppdu::At(number, micros) => {
                let mut header = vec![0, 0, 28, 0];
                header.extend((1_u32 | 1 << 1 | 1 << 19 | 1 << 20).to_le_bytes());
                header.extend(micros.to_le_bytes());
                header.extend([0x10, 0b111, 0b101, 7]);
                header.extend(number.to_le_bytes());
                header.extend([0; 4]);
                header
            }
        };
        kept.extend(frame);
        self.at += Duration::from_millis(1);
        let length = u32::try_from(kept.len()).unwrap();
        for word in [
            u32::try_from(self.at.as_secs()).unwrap(),
            self.at.subsec_micros(),
            length,
            length + more,
        ] {
            self.octets.extend(word.to_le_bytes());
        }
        self.octets.extend(kept);
        self
    }

    /// `frame` at 6 Mb/s, heard at `dbm`.
    fn at_level(self, dbm: i8, frame: &[u8]) -> Self {
        let mut kept = vec![0, 0, 11, 0];
        kept.extend(0b10_0110_u32.to_le_bytes());
        kept.extend([0x10, 12, dbm.cast_unsigned()]);
        kept.extend(frame);
        self.kept(&kept)
    }

    /// `kept`, a radiotap header and what was kept of the frame behind it.
    fn kept(mut self, kept: &[u8]) -> Self {
        self.at += Duration::from_millis(1);
        let length = u32::try_from(kept.len()).unwrap();
        for word in [
            u32::try_from(self.at.as_secs()).unwrap(),
            self.at.subsec_micros(),
            length,
            length,
        ] {
            self.octets.extend(word.to_le_bytes());
        }
        self.octets.extend(kept);
        self
    }

    /// Nothing for `time`.
    fn after(mut self, time: Duration) -> Self {
        self.at += time;
        self
    }

    fn sent(self, ppdu: Ppdu, number: u16) -> Self {
        self.heard(ppdu, &data(SENDER, number, false), 100)
    }

    fn again(self, ppdu: Ppdu, number: u16) -> Self {
        self.heard(ppdu, &data(SENDER, number, true), 100)
    }

    fn acked(self) -> Self {
        self.heard(Ppdu::Alone, &ack(SENDER), 0)
    }

    fn answered(self, from: u16, bits: u64) -> Self {
        self.heard(Ppdu::Alone, &block_ack(from, bits), 0)
    }

    /// The sender's row.
    fn row(&self) -> Row {
        let table = judge(&self.octets, &stations()).unwrap();
        table.station("sender").unwrap().clone()
    }

    /// The sender's frames, retries, acknowledged and unheard ones.
    fn counts(&self) -> [u64; 4] {
        let row = self.row();
        [row.frames, row.retries, row.acknowledged, row.unheard]
    }
}

fn stations() -> [Station; 2] {
    [("sender", SENDER), ("receiver", RECEIVER)].map(|(name, address)| Station {
        name: name.to_owned(),
        address: IndividualAddress::new(Eui48::new(address)).unwrap(),
    })
}

/// A QoS Data frame to the receiver, traffic identifier 0, an octet of its body and the FCS.
fn data(from: [u8; 6], number: u16, retry: bool) -> Vec<u8> {
    let mut frame = vec![0x88, if retry { 0x08 } else { 0 }, 0, 0];
    frame.extend(RECEIVER);
    frame.extend(from);
    frame.extend(RECEIVER);
    frame.extend((number << 4).to_le_bytes());
    frame.extend([0, 0, 0xaa, 0, 0, 0, 0]);
    frame
}

fn ack(to: [u8; 6]) -> Vec<u8> {
    let mut frame = vec![0xd4, 0, 0, 0];
    frame.extend(to);
    frame.extend([0; 4]);
    frame
}

/// The receiver's Compressed BlockAck for traffic identifier 0.
fn block_ack(from: u16, bits: u64) -> Vec<u8> {
    let mut frame = vec![0x94, 0, 0, 0];
    frame.extend(SENDER);
    frame.extend(RECEIVER);
    frame.extend([0x05, 0]);
    frame.extend((from << 4).to_le_bytes());
    frame.extend(bits.to_le_bytes());
    frame.extend([0; 4]);
    frame
}

#[test]
fn a_frame_heard_again_is_a_retry_and_no_other_frame() {
    let file = File::new()
        .sent(Ppdu::Alone, 7)
        .again(Ppdu::Alone, 7)
        .acked()
        .sent(Ppdu::Alone, 8)
        .acked();
    assert_eq!(file.counts(), [2, 1, 2, 0]);
    let row = file.row();
    // 31 octets were kept, and a hundred not.
    assert_eq!(row.lengths, [Count { of: 131, frames: 3 }]);
    assert_eq!(
        row.rates,
        [Count {
            of: Rate(Some(PhyRate::Legacy(LegacyRate::Ofdm6M))),
            frames: 3
        }]
    );
}

#[test]
fn an_ack_behind_no_frame_of_its_sender_is_for_one_that_was_not_heard() {
    let alone = File::new().acked();
    assert_eq!(alone.counts(), [0, 0, 0, 1]);
    // The Ack of the frame before is not heard either, so the second one is of another frame.
    let two = File::new().sent(Ppdu::Alone, 1).acked().acked();
    assert_eq!(two.counts(), [1, 0, 1, 1]);
    // A stranger's frame is not what it answers, nor one from long ago.
    let between = File::new()
        .sent(Ppdu::Alone, 1)
        .heard(Ppdu::Alone, &data(STRANGER, 1, false), 0)
        .acked();
    assert_eq!(between.counts(), [1, 0, 0, 1]);
    let late = File::new()
        .sent(Ppdu::Alone, 1)
        .after(Duration::from_millis(10))
        .acked();
    assert_eq!(late.counts(), [1, 0, 0, 1]);
}

#[test]
fn an_ack_of_a_frame_without_data_counts_nowhere() {
    let mut null = data(SENDER, 0, false);
    null[0] = 0xc8;
    let file = File::new().heard(Ppdu::Alone, &null, 0).acked();
    assert_eq!(file.counts(), [0; 4]);
    let mut management = data(SENDER, 0, false);
    management[0] = 0xd0;
    let file = File::new().heard(Ppdu::Alone, &management, 0).acked();
    assert_eq!(file.counts(), [0; 4]);
}

#[test]
fn a_block_ack_names_the_frames_that_were_not_heard() {
    let whole = File::new()
        .sent(Ppdu::In(1), 10)
        .sent(Ppdu::In(1), 11)
        .sent(Ppdu::In(1), 13)
        .answered(10, 0b1111);
    assert_eq!(whole.counts(), [3, 0, 3, 1]);
    let row = whole.row();
    assert_eq!((row.aggregates, row.longest), (1, 3));
    assert_eq!(row.rates[0].of.to_string(), "HT40 MCS 7 400 ns");
    // The next answer names the same ones and one more.
    let next = whole.sent(Ppdu::In(2), 14).answered(10, 0b1_1111);
    assert_eq!(next.counts(), [4, 0, 4, 1]);
    assert_eq!(next.row().aggregates, 2);
    // The one that was missed is heard as it comes again.
    let heard = next.again(Ppdu::In(3), 12);
    assert_eq!(heard.counts(), [5, 0, 5, 0]);
}

/// The TID stands in the four highest bits of the BA Control field (IEEE Std 802.11-2024, 9.3.1.8.1).
#[test]
fn the_block_acks_of_a_station_are_counted_by_their_tid() {
    let of_tid = |tid: u8| {
        let mut frame = block_ack(0, 1);
        frame[17] |= tid << 4;
        frame
    };
    let file = [7, 0, 0]
        .iter()
        .fold(File::new(), |file, tid| {
            file.heard(Ppdu::Alone, &of_tid(*tid), 0)
        })
        .heard(Ppdu::Alone, &ack(RECEIVER), 0);
    let told = |station| block_acks(&file.octets, Eui48::new(station)).unwrap();
    assert_eq!(told(RECEIVER), [(0, 2), (7, 1)].into());
    assert_eq!(told(SENDER), [].into());
}

/// As the stand's router gives them: a number a microsecond, and eight frames of one octet
/// within thirty of them; the next PPDU 430 behind. A frame of 1 131 octets takes 60 by itself.
#[test]
fn an_a_mpdu_is_told_by_the_time_between_its_frames_too() {
    let mut file = File::new();
    let frames = [(1, 0), (2, 3), (3, 6), (3, 6), (4, 9), (5, 439), (6, 442)];
    for (sequence, (number, micros)) in (0..).zip(frames) {
        file = file.sent(Ppdu::At(number, 1_000 + micros), sequence);
    }
    let row = file.row();
    assert_eq!((row.frames, row.aggregates, row.longest), (7, 2, 5));
    // An answer between two that lie as near is the end of the first.
    let answered = File::new()
        .sent(Ppdu::At(1, 0), 0)
        .answered(0, 1)
        .sent(Ppdu::At(2, 40), 1);
    assert_eq!(answered.row().aggregates, 2);
    let long = |file: File, number: u32, micros| {
        let frame = data(SENDER, u16::try_from(number).unwrap(), false);
        file.heard(Ppdu::At(number, micros), &frame, 1_100)
    };
    let file = long(long(File::new(), 1, 0), 2, 100);
    assert_eq!(file.row().aggregates, 1);
    let file = long(file, 3, 260);
    assert_eq!(file.row().aggregates, 2);
}

#[test]
fn a_frame_that_nobody_answers_is_not_acknowledged() {
    let file = File::new()
        .sent(Ppdu::In(1), 0)
        .sent(Ppdu::In(1), 1)
        .answered(0, 0b01);
    assert_eq!(file.counts(), [2, 0, 1, 0]);
}

#[test]
fn numbers_go_on_over_their_wrap() {
    let mut file = File::new();
    for number in [4_094, 4_095, 0, 1] {
        file = file.sent(Ppdu::In(1), number);
    }
    // The window starts before the wrap and ends behind it, and one frame was missed there.
    let file = file.answered(4_094, 0b1_1111);
    assert_eq!(file.counts(), [4, 0, 4, 1]);
    // A capture that begins at zero, whose first answer reaches behind it.
    let file = File::new().sent(Ppdu::In(1), 0).answered(4_095, 0b11);
    assert_eq!(file.counts(), [1, 0, 1, 1]);
}

#[test]
fn a_transmitter_that_begins_its_numbers_anew_sends_other_frames() {
    let file = File::new()
        .sent(Ppdu::In(1), 0)
        .sent(Ppdu::In(1), 1)
        .answered(0, 0b11)
        // A second stream: the same numbers, and no retries.
        .sent(Ppdu::In(2), 0)
        .sent(Ppdu::In(2), 1)
        .answered(0, 0b11);
    assert_eq!(file.counts(), [4, 0, 4, 0]);
    // A retry past the frame's lifetime is of another one, whose first went unheard.
    let file = File::new()
        .sent(Ppdu::Alone, 5)
        .after(Duration::from_secs(1))
        .again(Ppdu::Alone, 5);
    assert_eq!(file.counts(), [2, 0, 0, 0]);
}

#[test]
fn a_damaged_frame_and_an_answer_of_another_kind_are_told_apart() {
    let mut file = File::new().sent(Ppdu::Alone, 1);
    let flags = file.octets.len() - data(SENDER, 1, false).len() - 2;
    file.octets[flags] |= 0x40;
    let mut multi_sta = block_ack(0, u64::MAX);
    multi_sta[16] = 0x17;
    let file = file.heard(Ppdu::Alone, &multi_sta, 0);
    let table = judge(&file.octets, &stations()).unwrap();
    assert_eq!((table.damaged, table.unread_answers), (1, 1));
    assert_eq!(file.counts(), [0; 4]);
    assert_eq!(table.records, 2);
}

#[test]
fn a_file_that_is_cut_is_refused_with_the_record_it_ends_in() {
    let file = File::new().sent(Ppdu::Alone, 1).sent(Ppdu::Alone, 2);
    for lost in [1, 40] {
        let cut = &file.octets[..file.octets.len() - lost];
        assert_eq!(
            judge(cut, &stations()).unwrap_err(),
            Refusal::Cut { record: 1 }
        );
    }
    assert_eq!(judge(&[1, 2], &stations()), Err(Refusal::NoPcap));
    let mut ethernet = file.octets;
    ethernet[20] = 1;
    assert_eq!(judge(&ethernet, &stations()), Err(Refusal::LinkType(1)));
}

#[test]
fn a_station_at_an_end_of_the_capture_is_named() {
    let file = File::new()
        .sent(Ppdu::Alone, 1)
        .after(Duration::from_secs(5))
        .sent(Ppdu::Alone, 2);
    let table = judge(&file.octets, &stations()).unwrap();
    let within = |from, until| {
        table.within(Listened {
            from: Duration::from_millis(from),
            until: Duration::from_millis(until),
        })
    };
    let touch = |end| {
        Err(Touch {
            station: "sender".to_owned(),
            end,
        })
    };
    assert_eq!(within(100_000, 106_000), Ok(()));
    assert_eq!(within(100_001, 106_000), touch(End::Beginning));
    assert_eq!(within(100_000, 105_002), touch(End::End));
}

/// The header of a frame of the stand's router, 2026-12-24: seven fields of the first word, HT
/// 40 MHz MCS 7 with the short guard interval, its A-MPDU, a timestamp, and each antenna's.
#[test]
fn a_header_of_the_stand_s_router_reads() {
    let mut octets = vec![
        0x00, 0x00, 0x40, 0x00, 0x2b, 0x40, 0x58, 0xa0, 0x20, 0x08, 0x00, 0xa0, 0x20, 0x08, 0x00,
        0x00, 0x7a, 0x19, 0x8a, 0x26, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xa8, 0x09, 0x80, 0x04,
        0xea, 0x00, 0x00, 0x00, 0x07, 0x05, 0x07, 0x00, 0x00, 0x00, 0x3c, 0xd7, 0x31, 0x02, 0x00,
        0x00, 0x00, 0x00, 0x7a, 0x19, 0x8a, 0x26, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x01,
        0xe6, 0x00, 0xe8, 0x01,
    ];
    octets.extend([0x88, 0]);
    let read = radiotap::read(&octets).unwrap();
    assert_eq!((read.header, read.frame), (64, &[0x88, 0][..]));
    assert_eq!(read.signal.map(Dbm::get), Some(-22));
    assert_eq!(read.fcs, radiotap::Fcs::Absent);
    assert_eq!(read.aggregate, Some(0x0231_d73c));
    let Some(PhyRate::Ht(rate)) = read.rate else {
        panic!("{:?}", read.rate);
    };
    assert_eq!(
        (
            rate.mcs().index(),
            rate.bandwidth().width().mhz(),
            rate.short_gi()
        ),
        (7, 40, true)
    );
    // Cut in its fields, or longer than the record.
    assert_eq!(radiotap::read(&octets[..50]), None);
}

#[test]
fn an_he_rate_reads_where_the_header_knows_it() {
    // HE alone: MCS 9, one stream, 20 MHz, 2x HE-LTF and 1.6 us, BCC.
    let mut octets = vec![0, 0, 20, 0];
    octets.extend((1_u32 << 23).to_le_bytes());
    for word in [1_u16 << 5 | 1 << 14, 1 << 1, 9 << 8, 0, 1 << 4 | 2 << 6, 1] {
        octets.extend(word.to_le_bytes());
    }
    let rate = radiotap::read(&octets).unwrap().rate.unwrap();
    // IEEE Std 802.11-2024, Table 27-86: MCS 9 over 242 tones, one stream, 1.6 us.
    assert_eq!(rate.data_rate().kbps(), 108_333);
    // Its MCS is not said to be known.
    octets[8] = 0;
    assert_eq!(radiotap::read(&octets).unwrap().rate, None);
}

/// A frame of the first two octets `control` between two stations, `behind` its header.
fn between(control: [u8; 2], from: [u8; 6], to: [u8; 6], behind: &[u8]) -> Vec<u8> {
    let mut frame = Vec::from(control);
    frame.extend([0, 0]);
    for address in [to, from, to] {
        frame.extend(address);
    }
    frame.extend([0, 0]);
    frame.extend(behind);
    frame.extend([0; 4]);
    frame
}

/// Of a station's joining its Authentications count by their algorithm and its EAPOL while it is open, each
/// way. What is sealed, another station's or damaged counts nowhere.
#[test]
fn a_joining_is_told_by_its_frames_in_the_open() {
    const AUTHENTICATION: [u8; 2] = [0xb0, 0];
    const EAPOL: [u8; 10] = [0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e, 2, 3];
    let (ours, access_point) = (SENDER, RECEIVER);
    let quality_of_service = [&[6, 0][..], &EAPOL].concat();
    let mut file = File::new();
    for frame in [
        between(AUTHENTICATION, ours, access_point, &[3, 0, 1, 0, 0, 0]),
        between(AUTHENTICATION, access_point, ours, &[3, 0, 1, 0, 0, 0]),
        between(AUTHENTICATION, ours, access_point, &[0, 0, 1, 0, 0, 0]),
        between([0x08, 2], access_point, ours, &EAPOL),
        between([0x88, 1], ours, access_point, &quality_of_service),
        // Sealed, a stranger's, and data that is no EAPOL.
        between([0x08, 0x42], access_point, ours, &EAPOL),
        between([0x08, 2], access_point, STRANGER, &EAPOL),
        between(
            [0x08, 2],
            access_point,
            ours,
            &[0xaa, 0xaa, 3, 0, 0, 0, 8, 0],
        ),
    ] {
        file = file.heard(Ppdu::Alone, &frame, 0);
    }
    let heard = joining(&file.octets, Eui48::new(ours)).unwrap();
    let ways = |from_station, to_station| Ways {
        from_station,
        to_station,
    };
    assert_eq!(heard.sae, ways(1, 1));
    assert_eq!(heard.open, ways(1, 0));
    assert_eq!(heard.eapol, ways(1, 1));
    assert_eq!(heard.eapol_of_a_tid, ways(1, 0));
    assert_eq!(heard.asks, None);
}

/// What the station asks for is the RSNXE of its last Association Request.
#[test]
fn a_request_tells_its_extended_capabilities() {
    let request = |from, rsnxe: &[u8]| {
        let body = [&[0x11, 0, 1, 0][..], &[0, 1, b'n'], rsnxe].concat();
        between([0, 0], from, RECEIVER, &body)
    };
    let asks = |frames: &[Vec<u8>]| {
        let file = frames
            .iter()
            .fold(File::new(), |file, frame| file.heard(Ppdu::Alone, frame, 0));
        joining(&file.octets, Eui48::new(SENDER)).unwrap().asks
    };
    let one = request(SENDER, &[244, 1, 0x20]);
    let three = request(SENDER, &[244, 3, 0x22, 0, 0x20]);
    assert_eq!(asks(std::slice::from_ref(&one)), Some([0x20, 0, 0]));
    assert_eq!(asks(&[one, three.clone()]), Some([0x22, 0, 0x20]));
    assert_eq!(asks(&[request(SENDER, &[])]), None);
    assert_eq!(asks(&[request(STRANGER, &three[31..])]), None);
}

/// What a request says of HE is read of its own elements, and what a response says is the access point's: one to
/// another station is none. An element that is cut short says nothing.
#[test]
fn a_joining_tells_what_its_request_and_its_response_say_of_he() {
    let request = |elements: &[u8]| {
        let body = [&[0x11, 0, 1, 0][..], elements].concat();
        between([0, 0], SENDER, RECEIVER, &body)
    };
    let response = |to, status: u8, elements: &[u8]| {
        let body = [&[0x11, 0, status, 0, 1, 0xc0][..], elements].concat();
        between([0x10, 0], RECEIVER, to, &body)
    };
    let of = |frames: &[Vec<u8>]| {
        let file = frames
            .iter()
            .fold(File::new(), |file, frame| file.heard(Ppdu::Alone, frame, 0));
        let heard = joining(&file.octets, Eui48::new(SENDER)).unwrap();
        (heard.request, heard.response)
    };
    // Its MAC's six octets, and eleven of its PHY, whose bit 19 is the reception of STBC.
    let phy = [0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0];
    let maps = [0xfd, 0xff, 0xfe, 0xff];
    let capabilities = [&[255, 22, 35][..], &[0; 6], &phy, &maps].concat();
    let powers = [
        33, 2, 0xf5, 20, 255, 12, 60, 0, 0, 0, 1, 1, 2, 2, 4, 5, 0, 0,
    ];
    let operation = [255, 7, 36, 0, 0, 0, 1, 0xfd, 0xff];

    let whole = Request {
        he_mcs: Some([0xfd, 0xff, 0xfe, 0xff]),
        he_stbc: Some(true),
        power: Some([0xf5, 20]),
        ul_mu_power: Some([0, 0, 0, 1, 1, 2, 2, 4, 5, 0, 0]),
    };
    let granted = |status, basic_he| Some(Response { status, basic_he });
    let asks = request(&[&capabilities[..], &powers].concat());
    assert_eq!(
        of(&[asks.clone(), response(SENDER, 0, &operation)]),
        (Some(whole), granted(0, Some(0xfffd)))
    );
    // Another station's, and a second request without HE.
    assert_eq!(
        of(&[asks, response(STRANGER, 0, &operation), request(&[])]),
        (Some(Request::default()), None)
    );
    assert_eq!(of(&[response(SENDER, 17, &[])]), (None, granted(17, None)));
    // An access point that has an association of the station still puts it off, and then takes it.
    let file = [(SENDER, 30), (STRANGER, 30), (SENDER, 30), (SENDER, 0)]
        .into_iter()
        .fold(File::new(), |file, (to, status)| {
            file.heard(Ppdu::Alone, &response(to, status, &[]), 0)
        });
    let heard = joining(&file.octets, Eui48::new(SENDER)).unwrap();
    assert_eq!((heard.put_off, heard.response), (2, granted(0, None)));
    let cut = [255, 3, 35, 0, 0, 33, 1, 0xf5];
    assert_eq!(of(&[request(&cut)]).0, Some(Request::default()));
}

/// Data to `SENDER` in an HE PPDU of `format`, whose header says nothing else.
fn in_he(format: u8) -> Vec<u8> {
    let mut octets = vec![0, 0, 20, 0];
    octets.extend((1_u32 << 23).to_le_bytes());
    octets.push(format);
    octets.extend([0; 11]);
    octets.extend(between([0x08, 2], RECEIVER, SENDER, &[0; 8]));
    octets
}

#[test]
fn the_data_in_he_mu_is_counted_apart() {
    let file = File::new()
        .kept(&in_he(0))
        .kept(&in_he(2))
        .kept(&in_he(2))
        .kept(&in_he(3));
    let heard = levels(&file.octets, Eui48::new(SENDER)).unwrap();
    assert_eq!((heard.frames, heard.in_he_mu), (4, 2));
}

/// The format of an HE PPDU is the first two bits of the field, whose rate need not be told.
#[test]
fn an_he_ppdu_says_its_format_and_another_says_none() {
    let of = |format: u8| radiotap::read(&in_he(format)).unwrap().he;
    assert_eq!(
        [0, 1, 2, 3].map(of),
        [
            radiotap::HePpdu::Su,
            radiotap::HePpdu::ErSu,
            radiotap::HePpdu::Mu,
            radiotap::HePpdu::Tb
        ]
        .map(Some)
    );
    let mut colored = in_he(0);
    assert_eq!(
        radiotap::read(&colored).unwrap().color,
        None,
        "it is not told"
    );
    colored[8] |= 4;
    colored[12] = 37;
    assert_eq!(radiotap::read(&colored).unwrap().color, Some(37));
    let mut legacy = vec![0, 0, 9, 0];
    legacy.extend(0b100_u32.to_le_bytes());
    legacy.push(12);
    assert_eq!(radiotap::read(&legacy).unwrap().he, None);
}

/// The level and the rates are of the data frames to the one receiver: another's, and what is no data, are not counted.
#[test]
fn the_levels_are_of_the_data_to_one_receiver() {
    const DATA: [u8; 2] = [0x08, 2];
    let to = |receiver, control| between(control, RECEIVER, receiver, &[0; 8]);
    let file = File::new()
        .at_level(-31, &to(SENDER, DATA))
        .at_level(-47, &to(SENDER, DATA))
        .at_level(-33, &to(SENDER, DATA))
        .at_level(-90, &to(STRANGER, DATA))
        .at_level(-10, &to(SENDER, [0x10, 0]));
    let heard = levels(&file.octets, Eui48::new(SENDER)).unwrap();
    assert_eq!(heard.frames, 3);
    assert_eq!(
        [heard.weakest_dbm, heard.median_dbm, heard.strongest_dbm],
        [Some(-47), Some(-33), Some(-31)]
    );
    assert_eq!(heard.rates.values().sum::<u64>(), 3);
    let nobody = levels(&File::new().octets, Eui48::new(SENDER)).unwrap();
    assert_eq!((nobody.frames, nobody.median_dbm), (0, None));
}

/// The frames of a sender are told apart by their kind and their rate, each kind with its mean.
#[test]
fn the_frames_of_one_sender_are_told_by_kind_and_rate() {
    const DATA: [u8; 2] = [0x08, 1];
    const BLOCK_ACK: [u8; 2] = [0x94, 0];
    let of = |control, transmitter| between(control, transmitter, RECEIVER, &[0; 8]);
    let file = File::new()
        .at_level(-30, &of(BLOCK_ACK, SENDER))
        .at_level(-31, &of(BLOCK_ACK, SENDER))
        .at_level(-40, &of(DATA, SENDER))
        .at_level(-10, &of(BLOCK_ACK, STRANGER))
        // An Ack names whom it is to and not who sent it.
        .at_level(-10, &ack(SENDER));
    let sent = sent_by(&file.octets, Eui48::new(SENDER)).unwrap();
    let told: Vec<_> = sent
        .iter()
        .map(|(name, sent)| (name.as_str(), sent.frames, sent.mean_dbm))
        .collect();
    assert_eq!(
        told,
        [("BlockAck Ofdm6M", 2, -30.5), ("Data Ofdm6M", 1, -40.0)]
    );
}

/// One frame at the lowest rate, whenever it goes, is not the rate of the way, and is told with what it was. Two rates
/// that share the frames are none.
#[test]
fn a_way_goes_at_the_rate_of_most_of_its_data() {
    let data = |to| between([0x88, 0x01], SENDER, to, &[0, 0]);
    let again = between([0x88, 0x09], SENDER, RECEIVER, &[0, 0]);
    let null = between([0xc8, 0x01], SENDER, RECEIVER, &[0, 0]);
    let file = File::new()
        .heard(Ppdu::In(1), &data(RECEIVER), 0)
        .heard(Ppdu::In(1), &again, 0)
        .heard(Ppdu::In(1), &data(RECEIVER), 0)
        .heard(Ppdu::Alone, &data(RECEIVER), 0)
        .heard(Ppdu::Alone, &null, 0)
        // Another station's, and one to it.
        .heard(
            Ppdu::Alone,
            &between([0x88, 0x01], STRANGER, RECEIVER, &[0, 0]),
            0,
        )
        .heard(Ppdu::Alone, &null, 0);
    let from = Rates::of(&file.octets, Way::From(Eui48::new(SENDER))).unwrap();
    assert_eq!(from.data(), 4);
    let fast = |rate| matches!(rate, PhyRate::Ht(rate) if rate.mcs().index() == 7);
    assert!(from.most(fast) && !from.most(|rate| !fast(rate)));
    let told = from.told();
    let told: Vec<_> = told
        .iter()
        .map(|(name, frames, again)| (name.as_str(), *frames, *again))
        .collect();
    assert_eq!(
        told,
        [
            ("Data HT MCS 7 40 MHz short", 3, 1),
            ("Null Ofdm6M", 2, 0),
            ("Data Ofdm6M", 1, 0)
        ]
    );
    // The stranger's goes to the same receiver.
    let to = Rates::of(&file.octets, Way::To(Eui48::new(RECEIVER))).unwrap();
    assert_eq!(to.data(), 5);
    let shared =
        File::new()
            .heard(Ppdu::In(1), &data(RECEIVER), 0)
            .heard(Ppdu::Alone, &data(RECEIVER), 0);
    let shared = Rates::of(&shared.octets, Way::From(Eui48::new(SENDER))).unwrap();
    assert!(!shared.most(fast) && !shared.most(|rate| !fast(rate)));
}

/// The last request says which element it goes by.
#[test]
fn a_joining_tells_which_rsn_element_its_request_names() {
    let request = |elements: &[u8]| {
        let body = [&[0x11, 0, 1, 0][..], elements].concat();
        between([0, 0], SENDER, RECEIVER, &body)
    };
    let of = |elements: &[&[u8]]| {
        let file = elements.iter().fold(File::new(), |file, one| {
            file.heard(Ppdu::Alone, &request(one), 0)
        });
        joining(&file.octets, Eui48::new(SENDER)).unwrap().selection
    };
    let named = |variant| [0xdd, 5, 0x50, 0x6f, 0x9a, 0x2c, variant];
    let another = [0xdd, 5, 0x50, 0x6f, 0x9a, 0x20, 1];
    assert_eq!(of(&[&another]), None);
    let both = [&another[..], &named(1)].concat();
    assert_eq!(of(&[&named(0), &both]), Some(RsnVariant::RsneOverride));
    assert_eq!(of(&[&both, &named(0)]), Some(RsnVariant::Rsne));
}

/// The last request says whether the station can protect its management frames, and whether it asks for that.
#[test]
fn a_joining_tells_the_rsn_capabilities_of_its_request() {
    let request = |capabilities: &[u8]| {
        let suites = [
            &[1, 0, 0, 0x0f, 0xac, 4][..],
            &[1, 0, 0, 0x0f, 0xac, 4],
            &[1, 0, 0, 0x0f, 0xac, 8],
            capabilities,
        ]
        .concat();
        let element = [&[48, u8::try_from(suites.len()).unwrap()][..], &suites].concat();
        between(
            [0, 0],
            SENDER,
            RECEIVER,
            &[&[0x11, 0, 1, 0][..], &element].concat(),
        )
    };
    let of = |asked: &[&[u8]]| {
        let file = asked.iter().fold(File::new(), |file, one| {
            file.heard(Ppdu::Alone, &request(one), 0)
        });
        let heard = joining(&file.octets, Eui48::new(SENDER)).unwrap();
        heard.capabilities.map(|said| (said.mfpc(), said.mfpr()))
    };
    assert_eq!(of(&[&[]]), None);
    assert_eq!(of(&[&[0x80, 0]]), Some((true, false)));
    assert_eq!(of(&[&[0x80, 0], &[0xc0, 0]]), Some((true, true)));
}

/// A word that goes again is one absence, and so is the frame that ends it none. A report is told as it lay on the air.
#[test]
fn a_station_s_absences_and_its_reports_are_told() {
    let null = |flags| between([0x48, flags], SENDER, RECEIVER, &[]);
    let (sleeps, again, wakes) = (null(0x11), null(0x19), null(0x01));
    let report = [4, 0, 72, 1, 0, 73, 2, 0, 9];
    let mut file = File::new();
    for _ in 0..3 {
        file = file
            .heard(Ppdu::Alone, &sleeps, 0)
            .heard(Ppdu::Alone, &again, 0)
            .heard(Ppdu::Alone, &wakes, 0)
            // Another station's.
            .heard(
                Ppdu::Alone,
                &between([0x48, 0x11], STRANGER, RECEIVER, &[]),
                0,
            );
        file.at += Duration::from_millis(400);
    }
    let file = file
        .heard(
            Ppdu::Alone,
            &between([0xd0, 0], SENDER, RECEIVER, &report),
            0,
        )
        // Another action, and the access point's own word.
        .heard(
            Ppdu::Alone,
            &between([0xd0, 0], SENDER, RECEIVER, &[4, 4]),
            0,
        )
        .heard(
            Ppdu::Alone,
            &between([0xd0, 0], RECEIVER, SENDER, &report),
            0,
        )
        .heard(
            Ppdu::In(1),
            &between([0x88, 1], SENDER, RECEIVER, &[0; 40]),
            0,
        );
    let heard = Overlap::of(&file.octets, Eui48::new(SENDER)).unwrap();
    assert_eq!(heard.absences.len(), 3);
    assert_eq!(heard.pace(), Some(Duration::from_millis(404)));
    let reports: Vec<_> = heard.reports.iter().map(|one| &one.channels[..]).collect();
    assert_eq!(reports, [&[9][..]]);
    assert_eq!((heard.frames, heard.wide.len()), (12, 1));
}

/// The frames of 40 MHz that the access point sent behind its word of that width, and before the station answered one, are
/// those that it did not hear. What went at 20 MHz, before that word, or behind an answer is none of them.
#[test]
fn what_an_access_point_sent_before_the_station_heard_it_wide_is_counted() {
    let (station, access_point) = (SENDER, RECEIVER);
    let beacon = |second: u8| {
        let mut elements = vec![0; 12];
        elements.extend([0, 1, b'n', 61, 22, 13, second]);
        elements.extend([0; 20]);
        between([0x80, 0], access_point, STRANGER, &elements)
    };
    let data = |from: [u8; 6], to| between([0x88, 2], from, to, &[0; 40]);
    let ack = |to: [u8; 6]| [&[0xd4, 0, 0, 0][..], &to, &[0; 4]].concat();
    let of = |file: &File| Widening::of(&file.octets, Eui48::new(station)).unwrap();
    let file = File::new()
        .heard(Ppdu::Alone, &beacon(0), 0)
        // By this one the access point is known.
        .heard(Ppdu::Alone, &data(station, access_point), 0)
        .heard(Ppdu::In(1), &data(access_point, station), 0)
        .heard(Ppdu::Alone, &beacon(0), 0)
        .heard(Ppdu::Alone, &beacon(3), 0)
        .heard(Ppdu::Alone, &data(access_point, station), 0)
        .heard(Ppdu::Alone, &ack(access_point), 0)
        .heard(Ppdu::In(2), &data(access_point, station), 0)
        .heard(Ppdu::In(3), &data(access_point, station), 0);
    let ms = Duration::from_millis;
    let deaf = of(&file);
    assert_eq!(deaf.says, [(ms(0), Wide::No), (ms(4), Wide::Yes)]);
    assert_eq!((deaf.to_station, deaf.unheard, deaf.heard), (3, 2, None));
    let file = file
        // Another station's answer.
        .heard(Ppdu::Alone, &ack(STRANGER), 0)
        .heard(Ppdu::In(4), &data(access_point, station), 0)
        .heard(Ppdu::Alone, &ack(access_point), 0)
        .heard(Ppdu::In(5), &data(access_point, station), 0)
        .heard(Ppdu::In(6), &data(station, access_point), 0);
    let hears = of(&file);
    assert_eq!((hears.to_station, hears.unheard), (5, 2));
    assert_eq!(
        (hears.heard, hears.from_station),
        (Some(ms(10)), Some(ms(13)))
    );
}

/// A station's sleep is what its own data says of it; what goes to it is counted once, and told apart by that.
#[test]
fn a_station_s_sleep_is_told_with_what_it_was_sent_meanwhile() {
    const POLL: [u8; 2] = [0xa4, 0];
    /// A Null of the station's, by which it goes to sleep, and by which it wakes.
    const SLEEPS: [u8; 2] = [0x48, 0x11];
    const WAKES: [u8; 2] = [0x48, 0x01];
    const QOS_DATA: [u8; 2] = [0x88, 2];
    const AGAIN: [u8; 2] = [0x88, 0x0a];
    let (ours, access_point) = (SENDER, RECEIVER);
    let second = Duration::from_secs(1);
    let to_it = |control| between(control, access_point, ours, &[0, 0, 1, 2, 3]);
    let file = File::new()
        .heard(Ppdu::Alone, &to_it(QOS_DATA), 0)
        .heard(Ppdu::Alone, &between(SLEEPS, ours, access_point, &[]), 0)
        .after(second * 3)
        // It says so again, and a stranger says it too.
        .heard(Ppdu::Alone, &between(SLEEPS, ours, access_point, &[]), 0)
        .heard(Ppdu::Alone, &between(WAKES, STRANGER, access_point, &[]), 0)
        .heard(Ppdu::Alone, &between(POLL, ours, access_point, &[]), 0)
        .heard(
            Ppdu::Alone,
            &between(QOS_DATA, access_point, ours, &[0x80, 0]),
            0,
        )
        .heard(Ppdu::Alone, &to_it(AGAIN), 0)
        .heard(Ppdu::Alone, &between(WAKES, ours, access_point, &[]), 0)
        .after(second)
        .heard(Ppdu::Alone, &between(SLEEPS, ours, access_point, &[]), 0)
        .after(second)
        .heard(Ppdu::Alone, &to_it([0x48, 2]), 0);
    let slept = Sleep::of(&file.octets, Eui48::new(ours)).unwrap();
    assert_eq!((slept.naps, slept.polls), (2, 1));
    // Each frame takes a millisecond of the capture.
    assert_eq!((slept.asleep.as_secs(), slept.longest.as_secs()), (4, 3));
    assert_eq!((slept.to_it, slept.to_it_asleep, slept.packed), (2, 1, 1));
    assert_eq!(slept.came.len(), 2);
}

/// The beat is found wherever it lies in the period, and over its end too.
#[test]
fn what_waited_is_told_by_the_beat_that_it_was_made_by() {
    let ms = Duration::from_millis;
    // One waited for most of a period, which hides the widest empty stretch.
    let waited = [0, 90, 200, 3, 150, 395];
    for first in [0, 250, 480] {
        let times = (0_u64..)
            .zip(waited)
            .map(|(beat, waited)| ms(first + beat * 500 + waited))
            .collect::<Vec<_>>();
        assert_eq!(behind_the_beat(&times, ms(500)), waited.map(ms), "{first}");
    }
    assert_eq!(behind_the_beat(&[ms(7)], ms(500)), [Duration::ZERO]);
    assert_eq!(behind_the_beat(&[], ms(500)), []);
}

/// A beacon says by its own clock how late it went; a stranger's, and one without an interval, say nothing.
#[test]
fn a_beacon_s_lateness_is_its_timestamp_behind_the_interval() {
    const BEACON: [u8; 2] = [0x80, 0];
    let body = |timestamp: u64, interval: u16| {
        let mut body = Vec::from(timestamp.to_le_bytes());
        body.extend(interval.to_le_bytes());
        body.extend([0x11, 0]);
        body
    };
    let all = [0xff; 6];
    let mut file = File::new();
    for frame in [
        between(BEACON, SENDER, all, &body(102_400 * 7 + 90, 100)),
        between(BEACON, STRANGER, all, &body(5, 100)),
        between(BEACON, SENDER, all, &body(77, 0)),
        between(BEACON, SENDER, all, &body(102_400 * 9 - 1, 100)),
    ] {
        file = file.heard(Ppdu::Alone, &frame, 0);
    }
    assert_eq!(
        beacons_late(&file.octets, Eui48::new(SENDER)).unwrap(),
        [90, 102_399].map(Duration::from_micros)
    );
}

/// An access point's open Deauthentications are told with whom they are to and why; a sealed one, another's and another frame are not.
#[test]
fn the_open_ends_of_an_access_point_are_told() {
    const ENDS: [u8; 2] = [0xc0, 0];
    let mut file = File::new();
    for frame in [
        between(ENDS, SENDER, STRANGER, &[6, 0]),
        between([0xc0, 0x40], SENDER, STRANGER, &[7, 0]),
        between(ENDS, STRANGER, SENDER, &[3, 0]),
        between([0x80, 0], SENDER, STRANGER, &[9, 0]),
    ] {
        file = file.heard(Ppdu::Alone, &frame, 0);
    }
    let told = open_ends(&file.octets, Eui48::new(SENDER)).unwrap();
    let told = told.iter().map(|end| (end.to, end.reason));
    assert_eq!(told.collect::<Vec<_>>(), [(Eui48::new(STRANGER), 6)]);
}

#[test]
fn a_farewell_is_told_by_its_reason_or_as_encrypted() {
    let (ap, client) = ([2, 0, 0, 0, 0, 1], [2, 0, 0, 0, 0, 2]);
    let file = File::new()
        .heard(Ppdu::Alone, &between([0xa0, 0], ap, client, &[8, 0]), 0)
        // The same again, and one of the client's own.
        .heard(Ppdu::Alone, &between([0xa0, 0x08], ap, client, &[8, 0]), 0)
        .heard(Ppdu::Alone, &between([0xc0, 0], client, ap, &[3, 0]), 0)
        .heard(Ppdu::Alone, &between([0xc0, 0], ap, client, &[3, 0]), 0)
        .heard(Ppdu::Alone, &between([0xc0, 0x40], ap, client, &[0; 18]), 0);
    assert_eq!(
        farewells(&file.octets, Eui48::new(ap), Eui48::new(client)),
        Ok(vec![
            Farewell::Disassociation(8),
            Farewell::Deauthentication(3),
            Farewell::Protected,
        ])
    );
    assert_eq!(
        farewells_again(&file.octets, Eui48::new(ap), Eui48::new(client)),
        Ok(1)
    );
}

/// A farewell is told with how its receiver was by its own word: listening, woken for it, or asleep.
#[test]
fn a_farewell_is_set_against_its_receivers_waking() {
    const SLEEPS: [u8; 2] = [0x48, 0x11];
    const LISTENS: [u8; 2] = [0x48, 0x01];
    const ENDS: [u8; 2] = [0xc0, 0];
    let (ap, client) = ([2, 0, 0, 0, 0, 1], [2, 0, 0, 0, 0, 2]);
    let mut file = File::new();
    for frame in [
        between(LISTENS, client, ap, &[]),
        between(ENDS, ap, client, &[2, 0]),
        between(SLEEPS, client, ap, &[]),
        between(LISTENS, client, ap, &[]),
        between(ENDS, ap, client, &[2, 0]),
        between([0xc0, 0x08], ap, client, &[2, 0]),
        between(ENDS, ap, client, &[2, 0]),
        between(SLEEPS, client, ap, &[]),
        between(ENDS, ap, client, &[2, 0]),
    ] {
        file = file.heard(Ppdu::Alone, &frame, 0);
    }
    let were = receivers(&file.octets, Eui48::new(ap), Eui48::new(client)).unwrap();
    assert!(
        matches!(
            were[..],
            [
                Receiver::Listened,
                Receiver::Woke(_),
                Receiver::Listened,
                Receiver::Slept
            ]
        ),
        "{were:?}"
    );
}

/// Two networks of one beacon: the first one's, and "guest" with an RSN element of its own.
#[test]
fn a_beacon_of_a_set_tells_of_the_network_by_its_profile() {
    let guest = [
        &[83, 2, 0x11, 0, 0, 5][..],
        b"guest",
        &[85, 3, 1, 2, 0],
        &[48, 2, 1, 0],
    ]
    .concat();
    let all = |octet: u8| {
        let mut body = vec![0_u8; 12];
        (body[8], body[10]) = (100, 0x11);
        body.extend(b"\x00\x04home");
        body.extend([71, guest.len() as u8 + 3, 1, 0, guest.len() as u8]);
        body.extend(&guest);
        body.extend([127, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, octet]);
        let mut frame = between([0x80, 0], SENDER, [0xff; 6], &body);
        frame[16..22].copy_from_slice(&SENDER);
        frame
    };
    let heard = |octet| {
        let file = File::new().heard(Ppdu::Alone, &all(octet), 0);
        file.heard(Ppdu::Alone, &all(octet), 0).octets
    };
    let guest = Told {
        by_another: true,
        index: 1,
        members: 2,
        of_all: true,
        profile: vec![(0, None), (48, None)],
        beacons: 2,
    };
    assert_eq!(told(&heard(1), b"guest").unwrap(), Some(guest.clone()));
    let part = Told {
        of_all: false,
        ..guest
    };
    assert_eq!(told(&heard(0), b"guest").unwrap(), Some(part));
    let home = told(&heard(1), b"home").unwrap().unwrap();
    assert_eq!((home.by_another, home.index), (false, 0));
    assert_eq!(told(&heard(1), b"nobody").unwrap(), None);
}

/// A beacon of the access point's, each 100 time units, with a TIM of the period 2.
fn beacon(count: u8, control: u8, map: &[u8]) -> Vec<u8> {
    let body = [
        &[0; 8][..],
        &[100, 0, 0x11, 0],
        // A hidden name, which is before the TIM.
        &[0, 0],
        &[5, 3 + u8::try_from(map.len()).unwrap(), count, 2, control],
        map,
    ]
    .concat();
    let mut frame = between([0x80, 0], RECEIVER, [0xff; 6], &body);
    // What is cut off in a capture is the end of the map, and no FCS.
    frame.truncate(frame.len() - 4);
    frame
}

/// What went to a client is set against the last beacon: one that had its bit, one that had not as it slept or was awake, and one
/// that the listener missed. A stranger's bit, and the group's outside a DTIM beacon, say nothing.
#[test]
fn what_waited_is_set_against_the_bits_of_the_beacon_before_it() {
    const ALL: [u8; 6] = [0xff; 6];
    let interval = Duration::from_micros(102_400);
    let sleeps = |asleep| {
        let control = [0x48, if asleep { 0x11 } else { 0x01 }];
        between(control, SENDER, RECEIVER, &[])
    };
    let data = |to| between([0x08, 0x42], RECEIVER, to, &[0; 8]);
    let mut file = File::new();
    for frames in [
        // Of the identifier 1, by two beacons; the frame again is none of its own.
        vec![sleeps(true), beacon(1, 0, &[0b10])],
        vec![
            beacon(0, 0, &[0b10]),
            sleeps(false),
            data(SENDER),
            between([0x08, 0x4a], RECEIVER, SENDER, &[0; 8]),
            sleeps(true),
        ],
        // Another's bit, and the group's of a beacon that is no DTIM one.
        vec![beacon(1, 1, &[0b100]), data(SENDER), data(ALL)],
        vec![beacon(0, 1, &[0]), data(ALL), sleeps(false)],
        vec![beacon(1, 0, &[0]), data(SENDER), data(ALL)],
        // One that the listener missed.
        vec![],
        vec![data(SENDER)],
    ] {
        for frame in &frames {
            file = file.heard(Ppdu::Alone, frame, 0);
        }
        file = file.after(interval);
    }
    let waits = Waits::of(&file.octets, Eui48::new(RECEIVER), (Eui48::new(SENDER), 1)).unwrap();
    assert_eq!(
        waits,
        Waits {
            beacons: 5,
            with_its_bit: 2,
            longest_until_a_frame: 2,
            with_the_group_s: 1,
            to_it: Went {
                behind_its_bit: 1,
                to_one_asleep_unsaid: 1,
                to_one_awake: 1,
                behind_no_beacon: 1,
            },
            to_the_group: Went {
                behind_its_bit: 1,
                to_one_asleep_unsaid: 1,
                to_one_awake: 1,
                behind_no_beacon: 0,
            },
        }
    );
}

/// A beacon that was cut before its TIM, or within it, is refused: it would pass for one without a bit.
#[test]
fn a_beacon_kept_without_its_tim_says_nothing_of_who_waits() {
    let whole = beacon(1, 0, &[0b10]);
    let of = |kept: usize| {
        let file = File::new()
            .heard(Ppdu::Alone, &data(SENDER, 1, false), 0)
            .heard(Ppdu::Alone, whole.get(..kept).unwrap(), 0);
        Waits::of(&file.octets, Eui48::new(RECEIVER), (Eui48::new(SENDER), 1))
            .map(|waits| waits.with_its_bit)
    };
    assert_eq!(of(whole.len()), Ok(1));
    for short in 1..=8 {
        assert_eq!(
            of(whole.len() - short),
            Err(Untold::NoTim { record: 1 }),
            "{short}"
        );
    }
    let strangers = File::new().heard(
        Ppdu::Alone,
        &between([0x80, 0], STRANGER, [0xff; 6], &[0; 8]),
        0,
    );
    let none = Waits::of(
        &strangers.octets,
        Eui48::new(RECEIVER),
        (Eui48::new(SENDER), 1),
    );
    assert_eq!(none, Ok(Waits::default()));
}

/// The identifier is that of the response which took the station, and no other's.
#[test]
fn a_joining_tells_the_identifier_it_was_given() {
    let response = |status: u8, identifier: u8| {
        between(
            [0x10, 0],
            RECEIVER,
            SENDER,
            &[0x11, 0, status, 0, identifier, 0xc0],
        )
    };
    let of = |responses: &[Vec<u8>]| {
        let file = responses
            .iter()
            .fold(File::new(), |file, one| file.heard(Ppdu::Alone, one, 0));
        joining(&file.octets, Eui48::new(SENDER))
            .unwrap()
            .association
    };
    assert_eq!(of(&[response(0, 3), response(30, 9)]), Some(3));
    assert_eq!(of(&[response(17, 9)]), None);
}

/// Each frame between a station and its access point, with whether the next on the air answered it: a Message 1 that was
/// sent twice, the second time acknowledged, and what is no frame of the two between them.
#[test]
fn a_comeback_is_told_frame_by_frame() {
    use crate::{Step, between as comeback};
    const ACK: [u8; 2] = [0xd4, 0];
    let acknowledges = |to: [u8; 6]| [&ACK[..], &[0, 0], &to].concat();
    let message_1 = [
        &[0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e, 2, 3, 0, 117, 2, 0, 0x8a][..],
        &[0; 16],
    ]
    .concat();
    let mut file = File::new();
    for frame in [
        between([0xb0, 0], SENDER, RECEIVER, &[3, 0, 1, 0, 0, 0]),
        acknowledges(SENDER),
        between([0x10, 0], RECEIVER, SENDER, &[0, 0, 30, 0]),
        between([8, 2], RECEIVER, SENDER, &message_1),
        between([8, 2], STRANGER, RECEIVER, &message_1),
        acknowledges(RECEIVER),
        between([8, 0x0a], RECEIVER, SENDER, &message_1),
        acknowledges(RECEIVER),
        between([8, 0x42], RECEIVER, SENDER, &[0; 40]),
    ] {
        file = file.heard(Ppdu::Alone, &frame, 0);
    }
    let heard = comeback(&file.octets, Eui48::new(SENDER)).unwrap();
    let told = heard.iter().map(|one| {
        let is = match one.step {
            Step::Authentication { algorithm: 3, .. } => "sae",
            Step::AssociationResponse { status: 30 } => "put off",
            step if step.is_message_1() => "message 1",
            Step::Sealed { data: true, .. } => "sealed",
            _ => "another",
        };
        (is, one.from_station, one.retry, one.answered)
    });
    assert_eq!(
        told.collect::<Vec<_>>(),
        [
            ("sae", true, false, true),
            ("put off", false, false, false),
            ("message 1", false, false, false),
            ("message 1", false, true, true),
            ("sealed", false, false, false),
        ]
    );
}

/// The group's frames of one access point, sealed, by the Key IDs as they follow each other. What is open, for one receiver
/// or another's counts nowhere.
#[test]
fn the_group_s_keys_are_told_as_they_follow_each_other() {
    const SEALED: [u8; 2] = [0x08, 0x42];
    let all = [0xff; 6];
    let under = |key_id: u8| [1, 0, 0, 0x20 | key_id << 6, 0, 0, 0, 0];
    let with_qos = [&[0, 0][..], &under(2)].concat();
    let mut file = File::new();
    for frame in [
        between(SEALED, SENDER, all, &under(1)),
        between(SEALED, STRANGER, all, &under(3)),
        between(SEALED, SENDER, STRANGER, &under(0)),
        between([0x08, 0x02], SENDER, all, &under(3)),
        between(SEALED, SENDER, all, &under(1)),
        between([0x88, 0x42], SENDER, all, &with_qos),
        between(SEALED, SENDER, all, &under(1)),
    ] {
        file = file.heard(Ppdu::Alone, &frame, 0);
    }
    let told = group_keys(&file.octets, Eui48::new(SENDER)).unwrap();
    let told = told.iter().map(|under| (under.key_id, under.frames));
    assert_eq!(told.collect::<Vec<_>>(), [(1, 2), (2, 1), (1, 1)]);
}
