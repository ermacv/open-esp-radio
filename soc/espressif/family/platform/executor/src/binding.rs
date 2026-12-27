//! The executor's chip binding: the platform port it runs over and the one
//! static storage of the port's owned blocks.
//!
//! Rust has no generic statics, so the executor's code is generic over a
//! binding `B` and the chip's composition crate declares the concrete
//! statics once, with [`bind!`](crate::bind): the storage and the one waker
//! vtable.

use oer_portable_memory_placement::OnceValue;
use oer_soc_espressif_family_contracts_platform::{ExecutorPlatform, Platform};

/// A chip binding: the platform port the executor runs over, its storage
/// and its one waker vtable. Only [`bind!`](crate::bind) implements it.
pub trait Binding: Sized + 'static {
    /// The chip HAL's implementation of the platform contracts.
    type Port: ExecutorPlatform<Counter: oer_soc_espressif_family_drivers_system_timer::CounterLatch>
        + Platform;
    /// The binding's one storage of the port's owned blocks.
    fn storage() -> &'static Storage<Self::Port>;
    /// The binding's one waker vtable.
    fn waker_vtable() -> &'static crate::task::WakerVtable<Self>;
    /// What observes the executors' trace points: nothing, unless the binding says another.
    #[cfg(oer_trace)]
    fn observer() -> impl oer_portable_records_contracts_observer::Observer {
        oer_portable_records_contracts_observer::Noop
    }
    /// The pend of a level task's line on hart 0, as the chip's controller
    /// gives it.
    type LevelPend: oer_soc_espressif_family_interrupt_table::TaskLinePend<0>
        + oer_soc_espressif_family_interrupt_table::PendFromHart1;
}

/// What every context reads of the executor's platform, each in a cell that the one right to
/// it fills: the counter, and the line of each hart's executor.
pub struct Storage<P: ExecutorPlatform> {
    pub(crate) counter: OnceValue<P::Counter, P::CounterRight>,
    /// Boot lowers a line before it is published; only its handler lowers it after.
    pub(crate) line0: OnceValue<P::Line0, P::Line0Right>,
    pub(crate) line1: OnceValue<P::Line1, P::Line1Right>,
}

impl<P: ExecutorPlatform> Storage<P> {
    /// The empty storage, which [`bind!`](crate::bind) declares once.
    #[expect(
        clippy::new_without_default,
        reason = "the one storage is a static, built in a const context"
    )]
    pub const fn new() -> Self {
        Self {
            counter: OnceValue::new(),
            line0: OnceValue::new(),
            line1: OnceValue::new(),
        }
    }
}

/// Bind the executor to a chip: implement [`Binding`] for the marker type
/// `$binding` over the platform port `$port` and declare the binding's
/// storage and one waker vtable once in the calling crate. An image links
/// one binding.
///
/// ```ignore
/// /// The ESP32-S31's executor binding.
/// pub struct Esp32s31 { _private: () }
/// oer_soc_espressif_family_platform_executor::bind!(Esp32s31, oer_soc_espressif_esp32s31_hal::system::platform::Port, level pend oer_soc_espressif_esp32s31_hal::system::platform::TaskPend<0>);
/// ```
#[macro_export]
macro_rules! bind {
    ($binding:ident, $port:ty, level pend $pend:ty) => {
        impl $crate::Binding for $binding {
            type Port = $port;
            type LevelPend = $pend;
            #[inline(always)]
            fn storage() -> &'static $crate::Storage<$port> {
                // Every hart reads the lines and the counter latch.
                $crate::__bind::placed_static! {
                    static STORAGE: $crate::Storage<$port> = $crate::Storage::new(), in critical_data "executor_binding";
                }
                &STORAGE
            }
            #[inline(always)]
            fn waker_vtable() -> &'static $crate::task::WakerVtable<Self> {
                &WAKER_VTABLE
            }
        }

        /// The executor's one waker vtable.
        static WAKER_VTABLE: $crate::task::WakerVtable<$binding> =
            $crate::task::WakerVtable::new();
    };
}
