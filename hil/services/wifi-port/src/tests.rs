//! The service's own arithmetic.

use super::*;

#[test]
fn each_frames_payload_is_its_own() {
    for number in [0, 1, 255, 256, u16::MAX] {
        for length in [PAYLOAD, FULL] {
            let mut room = [0; FULL];
            let one = &mut room[..length];
            for (octet, of) in one.iter_mut().zip(payload(number, length)) {
                *octet = of;
            }
            assert_eq!(one[..2], number.to_le_bytes());
            assert!(is_payload(one, number));
            assert!(!is_payload(one, number.wrapping_add(1)));
            assert!(!is_payload(&one[..length - 1], number));
        }
    }
}

#[test]
fn the_longest_answer_fits_one_frame() {
    let received = Received {
        from: [FromPeer {
            whole: u16::MAX,
            mismatched: u16::MAX,
            first: Some(u16::MAX),
            last: Some(u16::MAX),
            behind: u16::MAX,
        }; PEERS],
        group: FromPeer {
            whole: u16::MAX,
            mismatched: u16::MAX,
            first: Some(u16::MAX),
            last: Some(u16::MAX),
            behind: u16::MAX,
        },
        probe_responses: u16::MAX,
        beacons: Beacons {
            heard: u16::MAX,
            risen: u16::MAX,
            stamps: Some((u64::MAX, u64::MAX)),
            late: Some((u32::MAX, u32::MAX)),
            late_sum: u32::MAX,
            late_by: [u16::MAX; 12],
            over_noise: Some((i8::MIN, i8::MAX)),
            kbps: Some((u32::MAX, u32::MAX)),
            untold: u16::MAX,
        },
        lent: u16::MAX,
        copied: u16::MAX,
        earlier_key: u16::MAX,
        refused: u16::MAX,
        taken_back: TakenBack {
            timed_out: u32::MAX,
            edge_missed: u32::MAX,
            gate_closed: u32::MAX,
            rts_unnamed: u32::MAX,
        },
        needs_stop: true,
    };
    let mut frame = [0; oer_protocols_host_link_wire::MAX_PAYLOAD];
    assert!(postcard::to_slice(&Taken::Taken(received), &mut frame).is_ok());
}

#[test]
fn a_beacon_has_risen_when_its_timestamp_is_above_the_last_ones() {
    let heard = |stamps: &[u64]| {
        let mut beacons = Beacons::default();
        let over = [40_i8, 38, 43];
        for (stamp, over) in stamps.iter().zip(over) {
            // Of the second no rate is told.
            let kbps = (over != 38).then_some(over.unsigned_abs().into());
            beacons.heard(*stamp, over, kbps);
        }
        beacons
    };
    assert_eq!(
        heard(&[7, 9, 12]),
        Beacons {
            heard: 3,
            risen: 2,
            stamps: Some((7, 12)),
            late: Some((7, 12)),
            late_sum: 28,
            late_by: [3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            over_noise: Some((38, 43)),
            kbps: Some((40, 43)),
            untold: 1,
        }
    );
    // Each is late by its own time.
    let due = u64::from(BEACON_MICROS);
    let late = heard(&[30, due + 4, 9 * due + 200]);
    assert_eq!((late.late, late.late_sum), (Some((4, 200)), 234));
    assert_eq!(
        heard(&[999, due + 1_000, 9 * due + 50_000]).late_by,
        [1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]
    );
    // A TSF that stands still.
    assert_eq!(heard(&[0, 0, 0]).risen, 0);
    assert_eq!(heard(&[]), Beacons::default());
}
