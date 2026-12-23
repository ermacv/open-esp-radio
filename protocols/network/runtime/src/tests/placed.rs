//! What a composition places, in statics the boot zeroes: nothing of it is in
//! the image's flash, and it is made where it stays.

use core::mem::MaybeUninit;

use oer_portable_memory_placement::zeroed::ZeroedStatic;
use oer_protocols_network_core::{ConnectionStorage, ImageNetwork};

use crate::{LendingLanes, ReturnLane, SeatStorage, SocketLanes, StopLane, down_lane, up_lane};

type Brand = ImageNetwork<()>;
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

    let socket: &'static mut _ = SocketLanes::place(SOCKET.try_take().unwrap());
    let lending: &'static mut _ = LendingLanes::place(LENDING.try_take().unwrap());
    let seats: &'static mut _ = SeatStorage::place(SEATS.try_take().unwrap());
    let table: &'static mut _ = ConnectionStorage::place(TABLE.try_take().unwrap());
    let home: &'static mut _ = ReturnLane::place(HOME.try_take().unwrap());
    let (stop, stopping) = STOP.try_take().unwrap().write(StopLane::empty()).split();
    stop.try_send(()).unwrap();
    assert_eq!(stopping.try_receive(), Some(()));
    let _ = (socket, lending, seats, table, home);
}
