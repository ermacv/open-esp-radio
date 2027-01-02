//! The host's commands to both roles: each is its role's ([`OfStation`], [`OfAccessPoint`]), and the radio with the end for
//! secrets, of which there is one, is lent to whichever needs it.

use oer::radio::Radio;
use oer::station::Asker;
use oer::time::Clock;
use oer_hil_agent::Either;
use oer_hil_agent::serve::{Ran, Run};
use oer_hil_images_access_point::commands::{self as ours, OfAccessPoint};
use oer_hil_images_station::commands::{self as its, OfStation};
use oer_hil_services_access_point as own;
use oer_hil_services_station as joined;

/// What both need.
pub struct Commands<'a, K: 'static, C> {
    pub station: OfStation<'static, K, C>,
    pub access_point: OfAccessPoint<'a, C>,
    pub radio: Radio<'static>,
    pub secrets: Asker<'static>,
}

impl<K: 'static, C: Clock> joined::Commander for Commands<'_, K, C> {
    async fn name_network(&mut self, asked: joined::NameNetwork) -> joined::Named {
        self.station.name_network(&mut self.secrets, asked).await
    }

    async fn connect(&mut self, asked: joined::Connect) -> joined::Connected {
        self.station.connect(asked).await
    }

    async fn disconnect(&mut self, asked: joined::Disconnect) -> joined::Disconnected {
        self.station.disconnect(asked).await
    }

    async fn end_radio(&mut self, joined::EndRadio: joined::EndRadio) -> joined::RadioEnded {
        its::ends(&mut self.radio).await
    }
}

impl<K: 'static, C: Clock> own::Commander for Commands<'_, K, C> {
    async fn name_network(&mut self, asked: own::NameNetwork) -> own::Named {
        self.access_point
            .name_network(&mut self.secrets, asked)
            .await
    }

    async fn serve(&mut self, asked: own::Serve) -> own::Served {
        self.access_point.serve(asked).await
    }

    async fn halt(&mut self, asked: own::Halt) -> own::Halted {
        self.access_point.halt(asked).await
    }

    async fn remove(&mut self, asked: own::Remove) -> own::Removed {
        self.access_point.remove(asked).await
    }

    async fn restart(&mut self, asked: own::Restart) -> own::Restarts {
        self.access_point.restart(asked)
    }

    async fn end_radio(&mut self, own::EndRadio: own::EndRadio) -> own::RadioEnded {
        ours::ends(&mut self.radio).await
    }
}

/// A command of either service, over the one value that carries both out.
impl<'a, K: 'static, C: Clock> Run<Commands<'a, K, C>> for Either<joined::Command, own::Command> {
    type Answer<'c>
        = Either<
        <joined::Command as Run<Commands<'a, K, C>>>::Answer<'c>,
        <own::Command as Run<Commands<'a, K, C>>>::Answer<'c>,
    >
    where
        Commands<'a, K, C>: 'c;

    async fn run<'c>(self, commander: &'c mut Commands<'a, K, C>) -> Ran<Self::Answer<'c>> {
        match self {
            Self::First(command) => command.run(commander).await.map(Either::First),
            Self::Second(command) => command.run(commander).await.map(Either::Second),
        }
    }
}
