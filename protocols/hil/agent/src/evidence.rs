//! The evidence of the boot, which every image under a test serves beside its services.

use core::marker::PhantomData;
use core::task::{Context, Poll};

use oer_protocols_hil_protocol::{
    GetBootStatus, GetCrashStack, GetStackDepths, GetTime, GetUnservedLines,
};
use oer_protocols_host_link_device::serve::{Frame, Place, Serve, Served, Written};
use oer_protocols_host_link_wire::{Credit, Request};

oer_protocols_host_link_device::service! {
    /// What a boot observed about itself and about the one before it, how deep its stacks went, which
    /// interrupts nobody serves, its time, and what an exception left on its stack.
    pub enum Evidence (observer = Boot, commands = NoCommand) {
        GetBootStatus(GetBootStatus) => observe boot_status,
        GetStackDepths(GetStackDepths) => observe stack_depths,
        GetUnservedLines(GetUnservedLines) => observe unserved_lines,
        GetTime(GetTime) => observe time,
        GetCrashStack(GetCrashStack) => observe crash_stack: CrashStack,
    }
}

/// The services `R` with the [`Evidence`] beside them.
pub struct Beside<R>(PhantomData<R>);

/// What observes for [`Beside`]: the boot, and the image's own observer.
pub struct Observers<'a, B, O> {
    pub boot: B,
    pub own: &'a mut O,
}

impl<B: Boot, O, R: Serve<O>> Serve<Observers<'_, B, O>> for Beside<R> {
    type Command = R::Command;
    type Streams = R::Streams;
    const STREAMS: usize = R::STREAMS;

    fn serve<'f>(
        asked: &Request<'_>,
        observers: &mut Observers<'_, B, O>,
        streams: &mut R::Streams,
        frame: Frame<'f>,
    ) -> Served<'f, Self::Command> {
        match Evidence::serve(asked, &mut observers.boot, &mut [], frame) {
            Served::Observed(written) => Served::Observed(written),
            Served::Command(never) => match never {},
            Served::Undecoded(frame) => Served::Undecoded(frame),
            Served::Unserved(frame) => R::serve(asked, observers.own, streams, frame),
        }
    }

    fn credit(streams: &mut R::Streams, credit: Credit) {
        R::credit(streams, credit);
    }

    fn poll_streams(
        streams: &mut R::Streams,
        observers: &mut Observers<'_, B, O>,
        cx: &mut Context<'_>,
    ) -> Poll<()> {
        R::poll_streams(streams, observers.own, cx)
    }

    fn say<'f>(
        at: usize,
        streams: &mut R::Streams,
        observers: &mut Observers<'_, B, O>,
        place: Place<'f>,
    ) -> Result<Written<'f>, Place<'f>> {
        R::say(at, streams, observers.own, place)
    }
}

/// Declares an image's key set: what every program over the link serves, the [`Evidence`], and
/// the services the image mounts
/// ([`image_keys!`](oer_protocols_host_link_device::image_keys!)).
///
/// ```ignore
/// oer_protocols_hil_agent::image_keys! {
///     /// What the AES image serves.
///     pub(crate) KEYS = [oer_hil_services_aes::Request]
/// }
/// ```
#[macro_export]
macro_rules! image_keys {
    ($(#[$meta:meta])* $vis:vis $name:ident = [$($service:ty),* $(,)?]) => {
        $crate::oer_protocols_host_link_device::image_keys! {
            $(#[$meta])* $vis $name = [$crate::evidence::Evidence, $($service),*]
        }
    };
}

#[cfg(test)]
mod tests;
