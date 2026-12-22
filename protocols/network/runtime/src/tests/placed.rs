//! What a composition places, in statics the boot zeroes: nothing of it is in
//! the image's flash, and it is made where it stays.

use core::mem::MaybeUninit;

use oer_portable_memory_placement::zeroed::ZeroedStatic;
use oer_protocols_network_core::{ConnectionStorage, LocalNetwork};

use crate::{LendingLanes, ReturnLane, SeatStorage, SocketLanes, StopLane, down_lane, up_lane};

/// A brand a static can name. No scope gives it out yet, so what lies here is
/// placed and never used: the types say that it can be.
type Brand = LocalNetwork<'static>;
const SIZE: usize = 256;

type Zeroed<T> = ZeroedStatic<MaybeUninit<T>>;

#[test]
fn each_storage_is_made_in_a_zeroed_static() {
    static SOCKET: Zeroed<SocketLanes<'static, 'static, Brand, SIZE, 8, 4, 4>> =
        ZeroedStatic::new();
    static LENDING: Zeroed<LendingLanes<'static, 'static, Brand, SIZE, 8, 4, 4, u32>> =
        ZeroedStatic::new();
    static SEATS: Zeroed<
        SeatStorage<'static, 'static, Brand, SIZE, 2, { up_lane(4) }, { down_lane(2) }, 2>,
    > = ZeroedStatic::new();
    static TABLE: Zeroed<ConnectionStorage<'static, 'static, Brand, SIZE, 2, 4, 4, 8, 2, 2, 1>> =
        ZeroedStatic::new();
    static HOME: Zeroed<ReturnLane<'static, 'static, Brand, SIZE, 8>> = ZeroedStatic::new();
    static STOP: Zeroed<StopLane> = ZeroedStatic::new();

    let socket: &'static mut _ = SocketLanes::place(SOCKET.take());
    let lending: &'static mut _ = LendingLanes::place(LENDING.take());
    let seats: &'static mut _ = SeatStorage::place(SEATS.take());
    let table: &'static mut _ = ConnectionStorage::place(TABLE.take());
    let home: &'static mut _ = ReturnLane::place(HOME.take());
    let (stop, stopping) = STOP.take().write(StopLane::empty()).split();
    stop.try_send(()).unwrap();
    assert_eq!(stopping.try_receive(), Some(()));
    let _ = (socket, lending, seats, table, home);
}
