//! What an application is lent of a radio: a station, an access point of ours and the radio itself as handles, each command a
//! method, and what stands of a role as a watch beside them.
//!
//! **A command's wait is not the command.** The exchange that carries it to the task of the [program](crate::program) is the
//! handle's own, so a wait that is let go loses nothing: each method says what goes on then. What a command needs is its
//! argument, and it is lent: the program keeps a copy for as long as it wants the role.
//!
//! **Why a command came to nothing is said by its answer alone.** A watch says how a role stands, now and as that changes:
//! beside a Connect it says what comes meanwhile, and its word of the Connect before may be the first that it has.

use oer_portable_memory_hand_over::exchange::{Asking, LetGo, Line};
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_core_controller::access_point::{AccessPointRefusal, Removed, Started};
use oer_protocols_ieee80211_core_controller::clients::Clients;
use oer_protocols_ieee80211_core_controller::station::{Connected, StationRefusal};
use oer_protocols_ieee80211_core_roles_ap::profile::ApProfile;
use oer_protocols_ieee80211_core_roles_sta::machine::StaProfile;

use crate::access_point_alone::{NetworkStands, ServeEnd};
use crate::program::RadioStop;
use crate::station_alone::application::{ConnectEnd, Standing};

/// Nobody serves the handle: the task that has the radio's controller is gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Unserved;

/// Why a Connect was not taken. Nothing changed, and the station has no copy of its network.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectRefused {
    /// The station is linked: a Disconnect goes before another network.
    Linked,
    /// A Connect whose wait was let go is at work yet: a Disconnect ends it.
    GoesOn,
    Unserved,
}

/// Why a Serve was not taken. Nothing changed, and the access point has no copy of its network.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServeRefused {
    /// A network runs: a halt goes before another.
    Serves,
    /// A Serve whose wait was let go is at work yet: a halt ends it.
    GoesOn,
    Unserved,
}

/// Why a client was not sent away.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RemoveRefused {
    /// No client has the address, or it leaves already.
    NotThere,
    Unserved,
}

/// What came of an earlier question of `line` is dropped, if something did: whether none is in work then.
fn rests<Q, A>(line: &mut Line<'_, Q, A>) -> bool {
    drop(line.try_came());
    line.is_free()
}

/// A station.
pub struct Station<'d, K> {
    connect: Line<'d, StaProfile<K>, ConnectEnd>,
    disconnect: Line<'d, (), ()>,
}

impl<'d, K> Station<'d, K> {
    /// The handle over the exchanges that carry its commands.
    pub const fn new(
        connect: Asking<'d, StaProfile<K>, ConnectEnd>,
        disconnect: Asking<'d, (), ()>,
    ) -> Self {
        Self {
            connect: Line::new(connect),
            disconnect: Line::new(disconnect),
        }
    }

    /// Link the station to `network`. It ends as a link stands, or as the station is given up: the policy has no attempt
    /// left. A network that is the same as that of the last Connect is joined with all that the station learnt of it.
    ///
    /// **Let go, the station goes on**, as often as its policy says, until a Disconnect or the radio's stop.
    ///
    /// # Errors
    ///
    /// It was not taken, and why.
    pub async fn connect(&mut self, network: &StaProfile<K>) -> Result<Connected, ConnectRefused> {
        if !rests(&mut self.connect) {
            return Err(ConnectRefused::GoesOn);
        }
        match self.connect.call(network.duplicate()).await {
            Ok(Ok(end)) => Ok(end),
            Ok(Err(StationRefusal::Linked)) => Err(ConnectRefused::Linked),
            // The first is a scan's, and the second of a program that asks nothing more of its controller.
            Ok(Err(StationRefusal::NotLinked | StationRefusal::ShutsDown)) | Err(LetGo(_)) => {
                Err(ConnectRefused::Unserved)
            }
        }
    }

    /// End the station's link, and its Connect. It ends as neither is left, and a Connect behind it is taken, to whichever
    /// network.
    ///
    /// **Let go, they end all the same.**
    ///
    /// # Errors
    ///
    /// Nobody serves it.
    pub async fn disconnect(&mut self) -> Result<(), Unserved> {
        self.disconnect.call(()).await.map_err(|_| Unserved)
    }
}

/// An access point of ours.
pub struct AccessPoint<'d, const CLIENTS: usize> {
    serve: Line<'d, ApProfile<CLIENTS>, ServeEnd>,
    halt: Line<'d, (), ()>,
    remove: Line<'d, IndividualAddress, Removed>,
}

impl<'d, const CLIENTS: usize> AccessPoint<'d, CLIENTS> {
    /// The handle over the exchanges that carry its commands.
    pub const fn new(
        serve: Asking<'d, ApProfile<CLIENTS>, ServeEnd>,
        halt: Asking<'d, (), ()>,
        remove: Asking<'d, IndividualAddress, Removed>,
    ) -> Self {
        Self {
            serve: Line::new(serve),
            halt: Line::new(halt),
            remove: Line::new(remove),
        }
    }

    /// Have `network` run. It ends as it does, or as the policy has no attempt left. Beside a station whose radio sleeps
    /// between beacons it comes up once the radio is awake, one sleep later at the most.
    ///
    /// **Let go, the network comes up all the same**, and runs until a halt or the radio's stop.
    ///
    /// # Errors
    ///
    /// It was not taken, and why.
    pub async fn serve(&mut self, network: &ApProfile<CLIENTS>) -> Result<Started, ServeRefused> {
        if !rests(&mut self.serve) {
            return Err(ServeRefused::GoesOn);
        }
        match self.serve.call(network.duplicate()).await {
            Ok(Ok(end)) => Ok(end),
            Ok(Err(AccessPointRefusal::Serves)) => Err(ServeRefused::Serves),
            // Of a program that asks nothing more of its controller.
            Ok(Err(AccessPointRefusal::ShutsDown)) | Err(LetGo(_)) => Err(ServeRefused::Unserved),
        }
    }

    /// End the network, every client told, and its Serve. It ends as neither is left.
    ///
    /// **Let go, they end all the same.**
    ///
    /// # Errors
    ///
    /// Nobody serves it.
    pub async fn halt(&mut self) -> Result<(), Unserved> {
        self.halt.call(()).await.map_err(|_| Unserved)
    }

    /// Send the client of `address` away. It answers as that is taken; the client's leave, which the watch of the clients says,
    /// comes as it was told, and one that sleeps is waited for, for its Listen Interval. It may join again.
    ///
    /// **Let go, the client leaves all the same.**
    ///
    /// # Errors
    ///
    /// Nobody was sent away, and why.
    pub async fn remove(&mut self, address: IndividualAddress) -> Result<(), RemoveRefused> {
        match self.remove.call(address).await {
            Ok(Removed::Leaves) => Ok(()),
            Ok(Removed::NotThere) => Err(RemoveRefused::NotThere),
            Err(LetGo(_)) => Err(RemoveRefused::Unserved),
        }
    }
}

/// The radio, whatever its roles are.
pub struct Radio<'d> {
    stop: Line<'d, (), ()>,
}

impl<'d> Radio<'d> {
    /// The handle over the program's one end for it.
    pub const fn new(stop: RadioStop<'d>) -> Self {
        Self {
            stop: Line::new(stop),
        }
    }

    /// Stop the radio: every role that runs ends, and all that is under the port is taken down. It ends as that is done. A
    /// Connect or a Serve that comes with it goes behind it, and makes the whole start.
    ///
    /// **Let go, the radio stops all the same.**
    ///
    /// # Errors
    ///
    /// Nobody serves it.
    pub async fn stop(&mut self) -> Result<(), Unserved> {
        self.stop.call(()).await.map_err(|_| Unserved)
    }
}

/// The next word of `line`, whose answerer gives one as something changed. A wait that was let go left its question there,
/// so nothing is missed between two calls.
async fn said<A>(line: &mut Line<'_, (), A>) -> Option<A> {
    line.ask(()).unwrap_or(());
    core::future::poll_fn(|cx| line.poll_came(cx)).await?.ok()
}

/// How a station stands.
pub struct StationWatch<'d>(Line<'d, (), Standing>);

impl<'d> StationWatch<'d> {
    /// The watch over the exchange that says it.
    pub const fn new(standing: Asking<'d, (), Standing>) -> Self {
        Self(Line::new(standing))
    }

    /// Wait until the station stands otherwise than was said last, the first word among it: the last state alone, of those
    /// that came between. `None`: nobody says anything more.
    ///
    /// **Let go, nothing is missed**: the next call has it.
    pub async fn changed(&mut self) -> Option<Standing> {
        said(&mut self.0).await
    }
}

/// How the network of an access point of ours stands.
pub struct NetworkWatch<'d>(Line<'d, (), NetworkStands>);

impl<'d> NetworkWatch<'d> {
    /// The watch over the exchange that says it.
    pub const fn new(standing: Asking<'d, (), NetworkStands>) -> Self {
        Self(Line::new(standing))
    }

    /// As [`StationWatch::changed`].
    pub async fn changed(&mut self) -> Option<NetworkStands> {
        said(&mut self.0).await
    }
}

/// A question for the table of the clients goes with its place, and the answer brings it back written.
type Table<'t, const CLIENTS: usize> = &'t mut Clients<CLIENTS>;
pub(crate) type AsksClients<'d, 't, const CLIENTS: usize> =
    Asking<'d, Table<'t, CLIENTS>, Table<'t, CLIENTS>>;

/// Where the place of the table is.
enum Place<'t, const CLIENTS: usize> {
    Here(Table<'t, CLIENTS>),
    /// With the question that is in work.
    Out,
}

/// Who is on the network of an access point of ours.
pub struct ClientsWatch<'d, 't, const CLIENTS: usize> {
    clients: Line<'d, Table<'t, CLIENTS>, Table<'t, CLIENTS>>,
    place: Place<'t, CLIENTS>,
}

impl<'d, 't, const CLIENTS: usize> ClientsWatch<'d, 't, CLIENTS> {
    /// The watch that reads into `place`, for as long as it is there.
    pub(crate) const fn new(
        clients: AsksClients<'d, 't, CLIENTS>,
        place: Table<'t, CLIENTS>,
    ) -> Self {
        Self {
            clients: Line::new(clients),
            place: Place::Here(place),
        }
    }

    /// Wait until somebody came or went since the last word, the first word among it: the table then. `None`: nobody says
    /// anything more.
    ///
    /// **Let go, nothing is missed**: the next call has it.
    pub async fn changed(&mut self) -> Option<&Clients<CLIENTS>> {
        if let Place::Here(place) = core::mem::replace(&mut self.place, Place::Out)
            && let Err(place) = self.clients.ask(place)
        {
            // Its place is here while no question of it is in work.
            self.place = Place::Here(place);
        }
        let came = core::future::poll_fn(|cx| self.clients.poll_came(cx)).await?;
        let (place, said) = match came {
            Ok(place) => (place, true),
            Err(LetGo(place)) => (place, false),
        };
        self.place = Place::Here(place);
        match &self.place {
            Place::Here(place) if said => Some(place),
            Place::Here(_) | Place::Out => None,
        }
    }
}
