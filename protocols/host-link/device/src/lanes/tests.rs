use core::cell::Cell;
use std::{vec, vec::Vec};

use oer_portable_time_model::VirtualClock;
use oer_protocols_host_link_line::{line, text};

use super::ends::Ends as _;
use super::*;

type Place = LanePlace<2>;

/// What the link has to say, one after the other: the lane, the lines lost, the values.
fn due(lanes: &mut impl LogLanes) -> Vec<(u8, u32, Vec<u8>)> {
    let mut all = Vec::new();
    while let Some(Due { lane, lost, line }) = lanes.next() {
        let values = line.map_or_else(Vec::new, |(_, line)| line.values().to_vec());
        all.push((lane.0, lost, values));
    }
    all
}

#[test]
fn a_line_that_is_not_let_through_is_not_made() {
    let clock = VirtualClock::<2>::default();
    let mut place = Place::new(Logs::FromTheStart(Level::Warn));
    let (mut lane, end) = place.split(text!("work"), &clock);
    let mut lanes = Lanes::new([end]);
    let made = Cell::new(0);
    let mut say = |level| {
        lane.say(level, || {
            made.set(made.get() + 1);
            line!(Info, "a line {}", 7_u8)
        })
    };
    assert_eq!(say(Level::Warn), Said::Queued);
    assert_eq!(say(Level::Info), Said::NotAsked);
    assert_eq!(made.get(), 1);
    assert_eq!(lanes.set(0b11, Some(Level::Info)), 0b01);
    assert_eq!(say(Level::Info), Said::Queued);
    assert_eq!(lanes.set(0b01, None), 0b01);
    assert_eq!(say(Level::Error), Said::NotAsked);
    assert_eq!(due(&mut lanes), vec![(1, 0, vec![1, 7]); 2]);
}

/// What a writer pays for a line that is lost is the count.
#[test]
fn a_line_that_finds_no_room_is_not_made() {
    let clock = VirtualClock::<2>::default();
    let mut place = Place::new(Logs::FromTheStart(Level::Info));
    let (mut lane, end) = place.split(text!("work"), &clock);
    let mut lanes = Lanes::new([end]);
    let mut made = 0_u8;
    let said: [Said; 3] = core::array::from_fn(|_| {
        lane.say(Level::Info, || {
            made += 1;
            line!(Info, "a line {}", made)
        })
    });
    assert_eq!(said, [Said::Queued, Said::Queued, Said::Lost]);
    assert_eq!(made, 2);
    assert_eq!(
        due(&mut lanes),
        [(1, 0, vec![1, 1]), (1, 0, vec![1, 2]), (1, 1, vec![])]
    );
}

#[test]
fn a_line_has_the_time_since_the_start() {
    let clock = VirtualClock::<2>::default();
    let mut place = Place::new(Logs::FromTheStart(Level::Info));
    let (mut lane, end) = place.split(text!("work"), &clock);
    let mut lanes = Lanes::new([end]);
    clock
        .advance(Duration::from_micros((1 << 32) + 1_500))
        .unwrap();
    assert_eq!(lane.say(Level::Info, || line!(Info, "now")), Said::Queued);
    let (at, _) = lanes.next().unwrap().line.unwrap();
    assert_eq!(at, Stamp(1_500));
}

#[test]
fn the_lanes_speak_in_turn_and_each_tells_its_own_loss() {
    let clock = VirtualClock::<2>::default();
    let mut places = [const { Place::new(Logs::FromTheStart(Level::Info)) }; 2];
    let [first, second] = &mut places;
    let (mut first, one) = first.split(text!("first"), &clock);
    let (mut second, two) = second.split(text!("second"), &clock);
    let mut lanes = Lanes::new([one, two]);
    for number in 0..5_u8 {
        first.say(Level::Info, || line!(Info, "{}", number));
    }
    second.say(Level::Info, || line!(Info, "{}", 9_u8));
    assert_eq!(
        due(&mut lanes),
        [
            (1, 0, vec![1, 0]),
            (2, 0, vec![1, 9]),
            (1, 0, vec![1, 1]),
            (1, 3, vec![]),
        ]
    );
    let said: Vec<_> = lanes
        .said()
        .iter()
        .map(|lane| (lane.name, lane.least))
        .collect();
    let least = Some(Level::Info);
    assert_eq!(said, [(text!("first"), least), (text!("second"), least)]);
}

#[test]
fn a_program_without_lanes_has_nothing_to_say() {
    let mut lanes = Lanes::none();
    assert!(lanes.next().is_none());
    assert_eq!(lanes.set(u16::MAX, Some(Level::Info)), 0);
}
