extern crate std;

use super::*;
use crate::DmaWindow;
use oer_portable_memory_placement::{OfOneTest, Own};
use oer_portable_values_bounded::Index;

oer_portable_memory_placement::own_series! { Taken; Checked; Shared; }

pub struct Window;

impl DmaWindow for Window {
    const RANGE: core::ops::Range<u32> = 0x4000_0000..0x4010_0000;
}

/// A descriptor of three words.
#[derive(bytemuck::Zeroable)]
#[repr(C)]
struct Descriptor([u32; 3]);

impl DmaLayout for Descriptor {
    type Window = Window;
}

/// The buffers beside the descriptors.
#[derive(bytemuck::Zeroable)]
#[repr(C, align(16))]
struct Buffers([u8; 48]);

impl DmaLayout for Buffers {
    type Window = Window;
}

/// The tests' own placement: a static of the test's image, never published.
macro_rules! test_static {
    (static $name:ident: $ty:ty = zeroed in $section:literal, for $right:ty;) => {
        // SAFETY: the test publishes no address of it to any hardware.
        static $name: DmaStatic<$right, $ty> = unsafe { DmaStatic::placed() };
    };
}

#[test]
#[expect(unsafe_code, reason = "a test's placement")]
fn a_placed_static_is_given_for_its_right_with_its_address() {
    test_static! { static CELL: Descriptor = zeroed in "test", for Own<Taken>; }
    let (value, at) = CELL.take(Own::right()).into_parts();
    assert_eq!(value.0, [0; 3]);
    assert_eq!(at.address().get(), host_base::<Window>());
}

#[test]
#[expect(unsafe_code, reason = "an arena's place over a test's placement")]
fn an_arena_over_a_dma_static_has_its_buffers_once() {
    crate::arena! {
        PlacementCheck: window Window, count 1, size 64, floor 0,
            placed by test_static in "placement_check", for Own<Checked>;
    }
    type Check = crate::arena::Arena<PlacementCheck, 64>;
    let (_arena, fresh) = Check::claim(Own::right());
    let mut fresh = fresh.into_iter();
    assert!(fresh.next().is_some(), "its one buffer, fresh");
    assert!(fresh.next().is_none());
}

/// Where a part lies in its pair, by the pointers of the test's memory, is
/// where its address lies from the pair's.
#[test]
fn the_two_of_a_pair_are_placed_where_the_pair_holds_them() {
    let pair: &'static mut (Descriptor, Buffers) =
        std::boxed::Box::leak(std::boxed::Box::new(bytemuck::Zeroable::zeroed()));
    let start = core::ptr::from_ref(pair).addr();
    let (descriptor, buffers) = Placed::host(pair).split();
    let base = usize::try_from(host_base::<Window>()).unwrap();
    let (value, at) = descriptor.into_parts();
    assert_eq!(
        usize::try_from(at.address().get()).unwrap() - base,
        core::ptr::from_ref(value).addr() - start
    );
    let (value, at) = buffers.into_parts();
    assert_eq!(
        usize::try_from(at.address().get()).unwrap() - base,
        core::ptr::from_ref(value).addr() - start
    );
    assert!(
        at.address().get().is_multiple_of(16),
        "aligned as its layout"
    );
}

#[test]
fn each_item_of_a_run_is_addressed_where_the_run_holds_it() {
    let run: &'static mut [Descriptor; 5] =
        std::boxed::Box::leak(std::boxed::Box::new(bytemuck::Zeroable::zeroed()));
    let start = core::ptr::from_ref(run).addr();
    let base = usize::try_from(host_base::<Window>()).unwrap();
    let (run, at) = Placed::host(run).into_parts();
    for index in Index::<5>::every() {
        let address = usize::try_from(at.element(index).address().get()).unwrap();
        let item = core::ptr::from_ref(index.entry(run)).addr();
        assert_eq!(address - base, item - start);
    }
}

#[test]
#[expect(unsafe_code, reason = "a test's placement")]
fn a_shared_static_has_the_same_address() {
    test_static! { static SHARED: Descriptor = zeroed in "test", for Own<Shared>; }
    let (value, at) = SHARED.share(Own::right()).into_parts();
    assert_eq!(value.0, [0; 3]);
    assert_eq!(at.address().get(), host_base::<Window>());
}
