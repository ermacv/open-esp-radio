//! How a program declares what it serves: [`service!`](crate::service!) and
//! [`image_keys!`](crate::image_keys!).

/// A program that serves nothing besides what the link does by itself
/// ([`Base`](oer_protocols_host_link_wire::base::Base)).
pub enum NoRequests {}

/// Two sets of services as one, and a command or an answer of either.
pub enum Either<A, B> {
    First(A),
    Second(B),
}

/// Declares a service: a type that names it and has its keys
/// ([`Service`](oer_protocols_host_link_wire::Service)), and the kind of each endpoint. An
/// **observation** is answered at once: a method of the observing value, called in the link's
/// step that heard the request, whose answer goes from where it lies into the frame. A
/// **command** is answered later: an `async` method of the commanding value, which the link
/// awaits beside its read of the stream; one is in work at a time. A **stream** is opened by an
/// observation, and three methods of the observing value are its: the opening, which says too
/// whether the stream is open now ([`Opened`](crate::serve::Opened)); whether there is an event;
/// and the event, which goes from where it lies into the frame. It is asked for one only while
/// the host has given credit. Where the event is to be made of what lies in a queue, the
/// observing value names a type of its own for it, `stream start (poll_ticks, next_ticks: Ticks)`,
/// which is the same message by its key.
///
/// ```ignore
/// oer_protocols_host_link_device::service! {
///     /// The wire's ends.
///     pub enum Request (observer = Observer, commands = Command, commander = Commander) {
///         Give(Give<'_>) => observe give,
///         Frames(Frames) => stream frames (poll_part, next_part),
///         Work(Work) => command work,
///     }
/// }
/// ```
///
/// It generates the service's type, `trait Observer` (one method an
/// observation, returning its endpoint's response), `enum Command` (the
/// commands with their requests) and, with `commander = …`, `trait
/// Commander` (one `async` method a command) with the command's run on it.
/// Without `commander`, the program runs the commands itself
/// ([`Run`](crate::serve::Run) for `Command`). A set that says `traps = true` may
/// end an answer in a trap: its commands return the response and an
/// [`After`](crate::serve::After). A handler that cannot answer still returns
/// its endpoint's response type: failures belong in that type.
///
/// An observation may borrow: its request from the frame that it came in, and its answer from
/// the observing value. A command owns its request, since another may come where it lay; its
/// answer may borrow from the commanding value, where it lies until it is written.
///
/// A program whose observer leaves an endpoint out does not compile:
///
/// ```compile_fail,E0046
/// # mod wire {
/// #     #[derive(serde::Serialize, serde::Deserialize, postcard_schema::Schema)]
/// #     pub struct Ask;
/// #     #[derive(serde::Serialize, serde::Deserialize, postcard_schema::Schema)]
/// #     pub struct Told;
/// #     oer_protocols_host_link_wire::messages! {
/// #         endpoint Ask = "doc/ask" => Told;
/// #         topic Told = "doc/told";
/// #     }
/// # }
/// oer_protocols_host_link_device::service! {
///     pub enum Request (observer = Observer, commands = Command) {
///         Ask(wire::Ask) => observe ask,
///     }
/// }
/// struct Program;
/// impl Observer for Program {}
/// ```
#[macro_export]
macro_rules! service {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident (
            observer = $observer:ident,
            commands = $commands:ident
            $(, commander = $commander:ident)?
            $(, traps = $traps:tt)?
        ) {
            $($body:tt)*
        }
    ) => {
        $crate::__service! {
            @split
            [$(#[$meta])*] [$vis] [$name] [$observer] [$commands]
            [$($commander)?] [$($traps)?]
            [] [] [] [] ; $($body)*
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __service {
    (
        @split $meta:tt $vis:tt $name:tt $observer:tt $commands:tt $commander:tt
        $traps:tt [$($all:tt)*] [$($observe:tt)*] [$($stream:tt)*] [$($command:tt)*] ;
        $variant:ident($ty:ty) => observe $method:ident $(, $($rest:tt)*)?
    ) => {
        $crate::__service! {
            @split $meta $vis $name $observer $commands $commander $traps
            [$($all)* ($ty)] [$($observe)* ($method $ty)] [$($stream)*] [$($command)*] ;
            $($($rest)*)?
        }
    };
    (
        @split $meta:tt $vis:tt $name:tt $observer:tt $commands:tt $commander:tt
        $traps:tt [$($all:tt)*] [$($observe:tt)*] [$($stream:tt)*] [$($command:tt)*] ;
        $variant:ident($ty:ty) => stream $method:ident ($poll:ident, $next:ident $(: $event:ident)?)
        $(, $($rest:tt)*)?
    ) => {
        $crate::__service! {
            @split $meta $vis $name $observer $commands $commander $traps
            [$($all)* ($ty)] [$($observe)*] [$($stream)* ($method $poll [$next $($event)?] $ty)]
            [$($command)*] ;
            $($($rest)*)?
        }
    };
    (
        @split $meta:tt $vis:tt $name:tt $observer:tt $commands:tt $commander:tt
        $traps:tt [$($all:tt)*] [$($observe:tt)*] [$($stream:tt)*] [$($command:tt)*] ;
        $variant:ident($ty:ty) => command $method:ident $(, $($rest:tt)*)?
    ) => {
        $crate::__service! {
            @split $meta $vis $name $observer $commands $commander $traps
            [$($all)* ($ty)] [$($observe)*] [$($stream)*]
            [$($command)* ($variant $method $ty)] ;
            $($($rest)*)?
        }
    };
    (
        @split [$(#[$meta:meta])*] [$vis:vis] [$name:ident] [$observer:ident]
        [$commands:ident] [$($commander:ident)?] $traps:tt
        [$(($ty:ty))*]
        [$(($om:ident $oty:ty))*]
        [$(($sm:ident $spoll:ident $snext:tt $sty:ty))*]
        [$(($cv:ident $cm:ident $cty:ty))*] ;
    ) => {
        $(#[$meta])*
        $vis enum $name {}

        impl $crate::oer_protocols_host_link_wire::Service for $name {
            const KEYS: &'static [$crate::oer_protocols_host_link_wire::Key] = &[
                $(
                    <$ty as $crate::oer_protocols_host_link_wire::Message>::KEY,
                    <
                        <$ty as $crate::oer_protocols_host_link_wire::Endpoint>::Response<'static>
                        as $crate::oer_protocols_host_link_wire::Message
                    >::KEY,
                )*
                $(
                    <
                        <$sty as $crate::oer_protocols_host_link_wire::Opens>::Event<'static>
                        as $crate::oer_protocols_host_link_wire::Message
                    >::KEY,
                )*
            ];
            const REQUESTS: &'static [$crate::oer_protocols_host_link_wire::Key] = &[
                $(<$ty as $crate::oer_protocols_host_link_wire::Message>::KEY,)*
            ];
        }

        /// What answers the service's observations, at once, and gives its streams' events.
        $vis trait $observer {
            $(
                fn $om(
                    &mut self,
                    request: $oty,
                ) -> <$oty as $crate::oer_protocols_host_link_wire::Endpoint>::Response<'_>;
            )*
            $(
                /// Opens the stream, anew if it is open.
                fn $sm(
                    &mut self,
                    request: $sty,
                ) -> $crate::serve::Opened<
                    <$sty as $crate::oer_protocols_host_link_wire::Endpoint>::Response<'_>,
                >;
                /// Ready while the open stream has an event; if not, `cx` hears of one.
                fn $spoll(&mut self, cx: &mut ::core::task::Context<'_>) -> ::core::task::Poll<()>;
                $crate::__next_event! { $snext $sty }
            )*
        }

        $crate::__nothing_observes! { [$($om)* $($sm)*] $observer }

        /// The service's commands, with their requests.
        $vis enum $commands {
            $($cv($cty),)*
        }

        impl<O: $observer> $crate::serve::Serve<O> for $name {
            type Command = $commands;
            type Streams = [$crate::serve::Stream; $crate::__count!($($sm)*)];
            const STREAMS: usize = $crate::__count!($($sm)*);
            fn serve<'f>(
                asked: &$crate::oer_protocols_host_link_wire::Request<'_>,
                observer: &mut O,
                streams: &mut Self::Streams,
                frame: $crate::serve::Frame<'f>,
            ) -> $crate::serve::Served<'f, $commands> {
                let _ = (&observer, &streams);
                $(if asked.key == <$oty as $crate::oer_protocols_host_link_wire::Message>::KEY {
                    return match $crate::oer_protocols_host_link_wire::read::<$oty>(asked.payload)
                    {
                        Ok(request) => $crate::serve::Served::Observed(
                            frame.write(&observer.$om(request)),
                        ),
                        Err(_) => $crate::serve::Served::Undecoded(frame),
                    };
                })*
                let [$($sm),*] = streams;
                $(if asked.key == <$sty as $crate::oer_protocols_host_link_wire::Message>::KEY {
                    return match $crate::oer_protocols_host_link_wire::read::<$sty>(asked.payload)
                    {
                        Ok(request) => $crate::serve::Served::Observed(
                            frame.write(&$sm.opened(asked.request, observer.$sm(request))),
                        ),
                        Err(_) => $crate::serve::Served::Undecoded(frame),
                    };
                })*
                $(if asked.key == <$cty as $crate::oer_protocols_host_link_wire::Message>::KEY {
                    return match $crate::oer_protocols_host_link_wire::read::<$cty>(asked.payload)
                    {
                        Ok(request) => $crate::serve::Served::Command($commands::$cv(request)),
                        Err(_) => $crate::serve::Served::Undecoded(frame),
                    };
                })*
                $crate::serve::Served::Unserved(frame)
            }
            fn credit(
                streams: &mut Self::Streams,
                credit: $crate::oer_protocols_host_link_wire::Credit,
            ) {
                for stream in streams {
                    stream.credit(credit);
                }
            }
            fn poll_streams(
                streams: &mut Self::Streams,
                observer: &mut O,
                cx: &mut ::core::task::Context<'_>,
            ) -> ::core::task::Poll<()> {
                let _ = (&observer, &cx);
                let [$($sm),*] = streams;
                let ready: [bool; $crate::__count!($($sm)*)] =
                    [$($sm.may_say() && observer.$spoll(cx).is_ready()),*];
                if ready.contains(&true) {
                    ::core::task::Poll::Ready(())
                } else {
                    ::core::task::Poll::Pending
                }
            }
            fn say<'f>(
                at: usize,
                streams: &mut Self::Streams,
                observer: &mut O,
                place: $crate::serve::Place<'f>,
            ) -> ::core::result::Result<$crate::serve::Written<'f>, $crate::serve::Place<'f>> {
                let _ = (&observer, at);
                let [$($sm),*] = streams;
                $crate::__say! { at place observer [$(($sm $snext $sty))*] }
            }
        }

        $crate::__commander! {
            [$($commander)?] [$vis] [$commands] $traps
            [$(($cv $cm $cty))*]
        }
    };
}

/// The event of the stream that stands at `at`: the streams are counted off, one after another.
#[doc(hidden)]
#[macro_export]
macro_rules! __say {
    ($at:ident $place:ident $observer:ident []) => {
        ::core::result::Result::Err($place)
    };
    ($at:ident $place:ident $observer:ident [($sm:ident [$snext:ident $($event:ident)?] $sty:ty) $($rest:tt)*]) => {
        match $at.checked_sub(1) {
            None => $sm.say::<$sty, _>($place, || $observer.$snext()),
            Some(_at) => $crate::__say! { _at $place $observer [$($rest)*] },
        }
    };
}

/// The method that gives a stream's next event, and the event's type where the observing value
/// names one of its own.
#[doc(hidden)]
#[macro_export]
macro_rules! __next_event {
    ([$next:ident] $ty:ty) => {
        /// The next event of the open stream, from where it lies; none while there is none.
        fn $next(
            &mut self,
        ) -> ::core::option::Option<
            <$ty as $crate::oer_protocols_host_link_wire::Opens>::Event<'_>,
        >;
    };
    ([$next:ident $event:ident] $ty:ty) => {
        /// The stream's event as it is written here: the same message, whose octets it may take
        /// from their place only as they are written.
        type $event<'e>: $crate::oer_protocols_host_link_wire::Message
        where
            Self: 'e;
        /// The next event of the open stream; none while there is none.
        fn $next(&mut self) -> ::core::option::Option<Self::$event<'_>>;
    };
}

/// How many names there are.
#[doc(hidden)]
#[macro_export]
macro_rules! __count {
    ($($name:ident)*) => {
        <[()]>::len(&[$($crate::__unit!($name)),*])
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __unit {
    ($name:ident) => {
        ()
    };
}

/// The commanding trait of a service that names one, and its commands' run.
#[doc(hidden)]
#[macro_export]
macro_rules! __commander {
    ([] $($rest:tt)*) => {};
    // Every command opens a stream: none has an answer of its own.
    ([$commander:ident] [$vis:vis] [$commands:ident] $traps:tt []) => {
        /// What answers the service's commands, later.
        $vis trait $commander {}

        impl<C: $commander> $crate::serve::Run<C> for $commands {
            type Answer<'c>
                = ::core::convert::Infallible
            where
                C: 'c;
            type Trap = $crate::__trap!($traps);
            async fn run(
                self,
                _: &mut C,
            ) -> $crate::serve::Ran<::core::convert::Infallible, Self::Trap> {
                match self {}
            }
        }
    };
    (
        [$commander:ident] [$vis:vis] [$commands:ident] $traps:tt
        [$(($cv:ident $cm:ident $cty:ty))*]
    ) => {
        /// What answers the service's commands, later.
        $vis trait $commander {
            $(
                fn $cm(
                    &mut self,
                    request: $cty,
                ) -> impl ::core::future::Future<
                    Output = $crate::__command_output!(
                        $traps
                        <$cty as $crate::oer_protocols_host_link_wire::Endpoint>::Response<'_>
                    ),
                >;
            )*
        }

        const _: () = {
            /// One command's answer, written from where it lies.
            pub enum Answer<'c> {
                $($cv(
                    <$cty as $crate::oer_protocols_host_link_wire::Endpoint>::Response<'c>,
                ),)*
            }

            impl $crate::serve::Answer for Answer<'_> {
                fn write<'f>(&self, frame: $crate::serve::Frame<'f>) -> $crate::serve::Written<'f> {
                    match *self {
                        $(Self::$cv(ref answer) => frame.write(answer),)*
                    }
                }
            }

            impl<C: $commander> $crate::serve::Run<C> for $commands {
                type Answer<'c>
                    = Answer<'c>
                where
                    C: 'c;
                type Trap = $crate::__trap!($traps);
                async fn run(
                    self,
                    commander: &mut C,
                ) -> $crate::serve::Ran<Answer<'_>, Self::Trap> {
                    match self {
                        $($commands::$cv(request) => Ok($crate::__command_then!(
                            $traps Answer::$cv, commander.$cm(request).await
                        )),)*
                    }
                }
            }
        };
    };
}

/// A service without observations is observed by nothing: `()`.
#[doc(hidden)]
#[macro_export]
macro_rules! __nothing_observes {
    ([] $observer:ident) => {
        impl $observer for () {}
    };
    ([$($om:ident)+] $observer:ident) => {};
}

/// A command's output: its response, and with `traps` what follows its write.
#[doc(hidden)]
#[macro_export]
macro_rules! __command_output {
    ([] $response:ty) => {
        $response
    };
    ([true] $response:ty) => {
        ($response, $crate::serve::After<$crate::serve::Trap>)
    };
}

/// A command's output as its answer and what follows its write.
#[doc(hidden)]
#[macro_export]
macro_rules! __command_then {
    ([] $wrap:path, $output:expr) => {
        ($wrap($output), $crate::serve::After::Nothing)
    };
    ([true] $wrap:path, $output:expr) => {{
        let (answer, after) = $output;
        ($wrap(answer), after)
    }};
}

/// What a service may ask for after an answer's write: `Infallible` unless it says
/// `traps = true`.
#[doc(hidden)]
#[macro_export]
macro_rules! __trap {
    ([]) => {
        ::core::convert::Infallible
    };
    ([true]) => {
        $crate::serve::Trap
    };
}

/// Declares a program's key set: the union of the keys of
/// [`Base`](oer_protocols_host_link_wire::base::Base) and of every service the program mounts,
/// sorted, as a constant [`ImageKeySet`](oer_protocols_host_link_wire::base::ImageKeySet). Its
/// length, order and wire bound are checked at compile time; a key two services share counts
/// once.
///
/// ```ignore
/// oer_protocols_host_link_device::image_keys! {
///     /// What the AES image serves.
///     pub(crate) KEYS = [oer_hil_services_aes::Request]
/// }
/// ```
///
/// Two services of one program that serve the same request do not compile:
///
/// ```compile_fail,E0080
/// oer_protocols_host_link_device::image_keys! {
///     KEYS = [oer_protocols_host_link_wire::base::Base]
/// }
/// const _: usize = KEYS.keys().len();
/// ```
#[macro_export]
macro_rules! image_keys {
    ($(#[$meta:meta])* $vis:vis $name:ident = [$($service:ty),* $(,)?]) => {
        $(#[$meta])*
        $vis const $name: $crate::oer_protocols_host_link_wire::base::ImageKeySet<'static> = {
            use $crate::oer_protocols_host_link_wire::{Key, base};
            const GROUPS: &[&[Key]] = &[
                <base::Base as $crate::oer_protocols_host_link_wire::Service>::KEYS,
                $(<$service as $crate::oer_protocols_host_link_wire::Service>::KEYS,)*
            ];
            const LENGTH: usize = match base::keys_len(GROUPS) {
                Some(length) => length,
                None => panic!("the image's services hold more keys than a usize counts"),
            };
            const SORTED: [Key; LENGTH] = match base::concat_keys(GROUPS) {
                Some(keys) => base::sorted_keys(keys),
                None => panic!("the image key array holds every service key"),
            };
            const REQUEST_GROUPS: &[&[Key]] = &[
                <base::Base as $crate::oer_protocols_host_link_wire::Service>::REQUESTS,
                $(<$service as $crate::oer_protocols_host_link_wire::Service>::REQUESTS,)*
            ];
            const REQUEST_LENGTH: usize = match base::keys_len(REQUEST_GROUPS) {
                Some(length) => length,
                None => panic!("the image's services serve more requests than a usize counts"),
            };
            const REQUESTS: [Key; REQUEST_LENGTH] = match base::concat_keys(REQUEST_GROUPS) {
                Some(keys) => base::sorted_keys(keys),
                None => panic!("the image request array holds every service request"),
            };
            if base::distinct_len(&REQUESTS) != REQUEST_LENGTH {
                panic!("two services of the image serve the same request");
            }
            const DISTINCT: [Key; base::distinct_len(&SORTED)] =
                match base::distinct_keys(&SORTED) {
                    Some(keys) => keys,
                    None => panic!("the image's distinct keys ascend"),
                };
            match base::ImageKeySet::new(&DISTINCT) {
                Ok(set) => set,
                Err(_) => panic!("the image key set must be sorted, distinct and wire-bounded"),
            }
        };
    };
}

#[cfg(test)]
mod tests;
