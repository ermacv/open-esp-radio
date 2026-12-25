//! The evidence of the boot, which every image under a test serves beside its services.

use core::marker::PhantomData;

use oer_protocols_hil_protocol::GetBootStatus;
use oer_protocols_host_link_device::serve::{Frame, Serve, Served};
use oer_protocols_host_link_wire::Request;

oer_protocols_host_link_device::service! {
    /// What a boot observed about itself and about the one before it.
    pub enum Evidence (observer = Boot, commands = NoCommand) {
        GetBootStatus(GetBootStatus) => observe boot_status,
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

    fn serve<'f>(
        asked: &Request<'_>,
        observers: &mut Observers<'_, B, O>,
        frame: Frame<'f>,
    ) -> Served<'f, Self::Command> {
        match Evidence::serve(asked, &mut observers.boot, frame) {
            Served::Observed(written) => Served::Observed(written),
            Served::Command(never) => match never {},
            Served::Undecoded(frame) => Served::Undecoded(frame),
            Served::Unserved(frame) => R::serve(asked, observers.own, frame),
        }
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
