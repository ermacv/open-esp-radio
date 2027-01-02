//! A lending socket: what its datagrams keep, and what each refusal says.

use oer_protocols_network_contracts_ethernet::{CopyReason, EthernetFrame, Holding};
use oer_protocols_network_wire::address::Ipv4Address;

use super::{
    Dropped, OUR_IP, PEER_IP, Port, PortFault, SIZE, Stack, at, best_effort, claimed, datagram,
    interface, run_with_group, udp_frame,
};
use crate::{
    Group, Intake, LoansRefused, NetEvent, NotLent, OpenRefused, Remote, with_local_network,
};

const PORT: u16 = 9;

fn arrives<B>(stack: &mut Stack<'_, B>, data: &[u8], holding: Holding) {
    stack
        .port_mut()
        .received
        .push_back((udp_frame(7, PORT, data), holding));
}

macro_rules! lending {
    ($test:expr) => {{
        run_with_group(interface(OUR_IP, 24, None), 4, $test);
    }};
}

#[test]
fn a_lendable_datagram_stays_in_the_port_s_buffer_under_a_loan() {
    lending!(|stack, group| {
        stack.pool().loans().pool(4, 1).unwrap();
        let socket = stack.open_lending(PORT, best_effort(), group, 2).unwrap();
        let free = stack.pool().free();
        arrives(stack, b"lent", Holding::Lendable);
        let mut dropped = Dropped::default();
        let Intake::Lent(lent) = stack.take_frame(at(0), &mut dropped, &()) else {
            panic!("a lendable datagram is lent");
        };
        assert_eq!(lent.flow, socket.flow());
        assert_eq!(lent.to, crate::SentTo::Us);
        assert_eq!(
            lent.remote,
            Remote {
                address: Ipv4Address::new(PEER_IP),
                port: 7
            }
        );
        let mut frame = lent.frame;
        let view = frame.view().unwrap();
        assert_eq!(view.payload.get(lent.data.clone()), Some(&b"lent"[..]));
        assert_eq!(stack.pool().free(), free, "no block holds it");
        assert_eq!(stack.pool().held(group), 0);
        assert_eq!(stack.pool().loans().outstanding(), 1);
        assert!(dropped.0.is_empty());
        stack.pool().loans().give_back(lent.loan);
        assert!(stack.pool().loans().released());
    });
}

/// However the port holds it, one with a wrong sum is told so, and is lent and copied to nobody.
#[test]
fn a_datagram_with_a_wrong_sum_is_not_lent() {
    for holding in [
        Holding::Lendable,
        Holding::Copied(CopyReason::Pressure),
        Holding::Copied(CopyReason::Format),
    ] {
        lending!(|stack, group| {
            stack.pool().loans().pool(4, 1).unwrap();
            let socket = stack.open_lending(PORT, best_effort(), group, 2).unwrap();
            let free = stack.pool().free();
            let mut frame = udp_frame(7, PORT, b"wrong");
            *frame.last_mut().unwrap() ^= 1;
            stack.port_mut().received.push_back((frame, holding));
            let mut dropped = Dropped::default();
            let taken = stack.take_frame(at(0), &mut dropped, &());
            assert!(matches!(taken, Intake::Read), "{holding:?}");
            assert_eq!(dropped.0, [NetEvent::Checksum], "{holding:?}");
            assert!(matches!(stack.receive(&socket), Ok(None)));
            assert!(stack.pool().loans().released());
            assert_eq!(stack.pool().free(), free);
        });
    }
}

#[test]
fn a_socket_at_its_credit_drops_with_no_credit_and_the_port_keeps_the_buffer() {
    lending!(|stack, group| {
        stack.pool().loans().pool(4, 1).unwrap();
        let socket = stack.open_lending(PORT, best_effort(), group, 1).unwrap();
        arrives(stack, b"first", Holding::Lendable);
        arrives(stack, b"second", Holding::Lendable);
        let mut dropped = Dropped::default();
        let Intake::Lent(first) = stack.take_frame(at(0), &mut dropped, &()) else {
            panic!("the credit takes one");
        };
        assert!(matches!(
            stack.take_frame(at(0), &mut dropped, &()),
            Intake::Read
        ));
        assert_eq!(dropped.0, [NetEvent::NotLent(NotLent::NoCredit)]);
        assert_eq!(stack.pool().loans().outstanding(), 1);
        assert!(
            matches!(stack.receive(&socket), Ok(None)),
            "nothing was copied"
        );
        // The returned loan frees the credit for the next.
        stack.pool().loans().give_back(first.loan);
        arrives(stack, b"third", Holding::Lendable);
        assert!(matches!(
            stack.take_frame(at(0), &mut dropped, &()),
            Intake::Lent(_)
        ));
    });
}

#[test]
fn a_pressure_copy_is_dropped_and_a_format_copy_goes_into_the_socket_s_group() {
    lending!(|stack, group| {
        stack.pool().loans().pool(4, 1).unwrap();
        let socket = stack.open_lending(PORT, best_effort(), group, 1).unwrap();
        let free = stack.pool().free();
        arrives(stack, b"pressed", Holding::Copied(CopyReason::Pressure));
        let mut dropped = Dropped::default();
        assert!(matches!(
            stack.take_frame(at(0), &mut dropped, &()),
            Intake::Read
        ));
        assert_eq!(dropped.0, [NetEvent::PressureCopy]);
        assert_eq!(stack.pool().free(), free);
        arrives(stack, b"formed", Holding::Copied(CopyReason::Format));
        assert!(matches!(
            stack.take_frame(at(0), &mut dropped, &()),
            Intake::Read
        ));
        assert_eq!(dropped.0, [NetEvent::PressureCopy], "a format copy is kept");
        assert_eq!(stack.pool().held(group), 1);
        let datagram = datagram(stack.receive(&socket).unwrap().unwrap());
        assert_eq!(datagram.block.octets(), b"formed");
        assert!(stack.pool().loans().released(), "a copy takes no loan");
        stack.pool().give(datagram.block);
    });
}

#[test]
fn a_copying_socket_copies_a_lendable_frame_without_a_loan() {
    lending!(|stack, group| {
        stack.pool().loans().pool(4, 1).unwrap();
        let socket = stack.open_in(PORT, best_effort(), group).unwrap();
        arrives(stack, b"copied", Holding::Lendable);
        let mut dropped = Dropped::default();
        assert!(matches!(
            stack.take_frame(at(0), &mut dropped, &()),
            Intake::Read
        ));
        let datagram = datagram(stack.receive(&socket).unwrap().unwrap());
        assert_eq!(datagram.block.octets(), b"copied");
        assert!(stack.pool().loans().released());
        stack.pool().give(datagram.block);
    });
}

#[test]
fn a_credit_the_account_cannot_hold_refuses_the_socket_and_changes_nothing() {
    lending!(|stack, group| {
        stack.pool().loans().pool(4, 3).unwrap();
        assert_eq!(
            stack.open_lending(PORT, best_effort(), group, 2).err(),
            Some(OpenRefused::Loans(LoansRefused::Pool { room: 1 }))
        );
        // The port stayed free, and the account lends nothing.
        let socket = stack.open_in(PORT, best_effort(), group).unwrap();
        arrives(stack, b"copied", Holding::Lendable);
        let mut dropped = Dropped::default();
        assert!(matches!(
            stack.take_frame(at(0), &mut dropped, &()),
            Intake::Read
        ));
        assert!(stack.receive(&socket).unwrap().is_some());
    });
}

#[test]
fn a_close_takes_the_credit_back_and_a_held_loan_counts_until_it_returns() {
    lending!(|stack, group| {
        stack.pool().loans().pool(2, 0).unwrap();
        let socket = stack.open_lending(PORT, best_effort(), group, 2).unwrap();
        arrives(stack, b"held", Holding::Lendable);
        let mut dropped = Dropped::default();
        let Intake::Lent(held) = stack.take_frame(at(0), &mut dropped, &()) else {
            panic!("lent");
        };
        let _closing = stack.close(socket).unwrap();
        assert_eq!(
            stack.pool().loans().outstanding(),
            1,
            "a close returns nothing"
        );
        // Another lending socket finds the held buffer counted against it.
        assert_eq!(
            stack.open_lending(PORT + 1, best_effort(), group, 2).err(),
            Some(OpenRefused::Loans(LoansRefused::Pool { room: 1 }))
        );
        stack.pool().loans().give_back(held.loan);
        assert!(
            stack
                .open_lending(PORT + 1, best_effort(), group, 2)
                .is_ok()
        );
        assert!(stack.pool().loans().released());
    });
}

#[test]
fn a_port_that_keeps_no_buffer_ends_the_loan_at_once() {
    lending!(|stack, group| {
        stack.pool().loans().pool(4, 1).unwrap();
        let _socket = stack.open_lending(PORT, best_effort(), group, 1).unwrap();
        stack.port_mut().faults.inject(PortFault::KeepsNothing);
        arrives(stack, b"kept", Holding::Lendable);
        let mut dropped = Dropped::default();
        assert!(matches!(
            stack.take_frame(at(0), &mut dropped, &()),
            Intake::Read
        ));
        assert!(stack.pool().loans().released());
    });
}

/// A lending socket behind more sockets than the account has places has its credit and its loan.
#[test]
fn a_lender_s_place_is_no_socket_s_number() {
    with_local_network(|right| {
        let (mut pool, brand) = claimed(right);
        pool.loans().pool(crate::LENDERS, 0).unwrap();
        let mut stack: super::ported::NetworkOwner<'_, _, SIZE, 20, 1, 1, 2, Port> =
            super::ported::NetworkOwner::new(
                brand,
                interface(OUR_IP, 24, None),
                pool,
                Port::default(),
            );
        for port in 0..10 {
            stack.open(5000 + port, best_effort()).unwrap();
        }
        let first = stack
            .open_lending(PORT, best_effort(), Group::shared(), 1)
            .unwrap();
        stack
            .port_mut()
            .received
            .push_back((udp_frame(7, PORT, b"lent"), Holding::Lendable));
        let Intake::Lent(lent) = stack.take_frame(at(0), &mut (), &()) else {
            panic!("a lendable datagram is lent");
        };
        assert_eq!(lent.flow, first.flow());
        // As many lend as the account has places, and no more.
        stack.pool().loans().give_back(lent.loan);
        stack.pool().loans().pool(2 * crate::LENDERS, 0).unwrap();
        for port in 1..=crate::LENDERS {
            let port = PORT + u16::try_from(port).unwrap();
            let opened = stack.open_lending(port, best_effort(), Group::shared(), 1);
            if usize::from(port - PORT) < crate::LENDERS {
                opened.unwrap();
            } else {
                let full = OpenRefused::Loans(LoansRefused::NoPlace);
                assert_eq!(opened, Err(full));
            }
        }
    });
}
