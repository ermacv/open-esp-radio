//! The other side of the station's SAE for its tests: an access point with
//! `security/rsn`'s responder, and the curve engine beside both.

use oer_protocols_ieee80211_testing_model::engines::{Unstopped, software};
use std::vec::Vec;

use oer_portable_crypto_contracts_engine::block::EngineStopped;
use oer_portable_crypto_contracts_engine::curve::{Completion, Operation};
use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource};
use oer_portable_time_values::{Instant, NonZeroDuration};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_core_security_rsn::sae::SaePassword;
use oer_protocols_ieee80211_core_security_rsn::sae::anti_clogging::{SaeTokenKey, SaeTokenPeriod};
use oer_protocols_ieee80211_core_security_rsn::sae::computation::{Progress, SaeCredential};
use oer_protocols_ieee80211_core_security_rsn::sae::responder::{
    SaeAccepted, SaeFrame, SaeLent, SaePolicy, SaeReceived, SaeReply, SaeResponder, SaeRoom,
};
use oer_protocols_ieee80211_core_security_rsn::sae::station::SaeCommitting;
use oer_protocols_ieee80211_core_security_rsn::sae::token::{SaeTokenDerivation, SaeTokenProgress};
use oer_protocols_ieee80211_wire::management::AuthenticationTransaction;
use oer_protocols_ieee80211_wire::sae::{SAE_COMMIT_LEN, SaeOfferedCommit};
use oer_protocols_ieee80211_wire::security::SaePwe;
use oer_protocols_ieee80211_wire::sequence::SequenceControl;
use oer_protocols_ieee80211_wire::status::StatusCode;

/// A curve engine in software that counts what it was asked, and stops at the
/// operation `stop`, counted from zero.
#[derive(Default)]
pub(crate) struct Curve {
    pub stop: Option<usize>,
    pub asked: usize,
}

impl Curve {
    pub fn run<A>(&mut self, operation: Operation<'_, A>) -> Completion<A> {
        let stops = self.stop == Some(self.asked);
        self.asked += 1;
        if !stops {
            return oer_portable_crypto_software_curve::run(operation);
        }
        match operation {
            Operation::Multiply { asked, .. } => asked.stopped(EngineStopped),
            Operation::Check { asked, .. } => asked.stopped(EngineStopped),
            Operation::Add { asked, .. } => asked.stopped(EngineStopped),
            Operation::Map { asked, .. } => asked.stopped(EngineStopped),
            Operation::Decompress { asked, .. } => asked.stopped(EngineStopped),
        }
    }
}

/// Draws of one octet each, another one every time.
pub(crate) struct Draws(pub u8);

impl RandomSource for Draws {
    fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
        self.0 += 1;
        octets.fill(self.0);
        Ok(())
    }
}

/// The credential of `password` on the network `ssid`.
pub(crate) fn credential(ssid: &[u8], password: &[u8]) -> SaeCredential {
    named_credential(ssid, password, None)
}

/// The same, whose token was made with `identifier`.
pub(crate) fn named_credential(
    ssid: &[u8],
    password: &[u8],
    identifier: Option<&[u8]>,
) -> SaeCredential {
    let password = SaePassword::new(password).unwrap();
    let mut derivation =
        SaeTokenDerivation::new(ssid, &password, identifier, &mut software()).unwrap();
    loop {
        let completion = oer_portable_crypto_software_curve::run(derivation.operation().unwrap());
        if let SaeTokenProgress::Derived(token) = derivation.completed(completion).unwrap() {
            return SaeCredential { password, token };
        }
    }
}

/// An access point that says its Commit and its Confirm at once, as the
/// standard's side does that has the other's Commit before its own went.
pub(crate) struct Eager {
    pub commit: Vec<u8>,
    pub confirm: Vec<u8>,
}

impl Eager {
    /// Its answer to the station's Commit `body`, by `pwe`.
    pub fn new(
        local: [u8; 6],
        station: [u8; 6],
        credential: &SaeCredential,
        pwe: SaePwe,
        body: &[u8],
    ) -> Self {
        let (local, station) = (Eui48::new(local), Eui48::new(station));
        let mut committing =
            SaeCommitting::new(credential, pwe, (local, station), &mut software()).unwrap();
        let committed = loop {
            let completion =
                oer_portable_crypto_software_curve::run(committing.operation(credential).unwrap());
            match committing
                .completed(completion, credential, (&mut software(), &mut Draws(0x40)))
                .unwrap()
            {
                Progress::Next(next) => committing = next,
                Progress::Done(committed) => break committed,
            }
        };
        let mut commit = [0; SAE_COMMIT_LEN];
        let length = committed
            .values()
            .encode(
                oer_protocols_ieee80211_wire::sae::SaeCommitBeside::nameless(pwe, None),
                &mut commit,
            )
            .unwrap()
            .len();
        let claim = committed
            .offered(SaeOfferedCommit::parse(body, pwe).unwrap(), &mut software())
            .unwrap();
        let mut keying = committed.keying(claim);
        let keys = loop {
            let operation = keying.operation(&committed).unwrap();
            let completion = oer_portable_crypto_software_curve::run(operation);
            let keys = keying.completed(&committed, completion, &mut software());
            if let Some(keys) = keys.unwrap() {
                break keys;
            }
        };
        Self {
            commit: commit[..length].to_vec(),
            confirm: keys.own_confirm(1, &mut software()).done().to_vec(),
        }
    }
}

/// An access point that answers one station.
pub(crate) struct AccessPoint {
    responder: SaeResponder<'static, 1>,
    credential: SaeCredential,
    tokens: SaeTokenKey,
    station: IndividualAddress,
}

impl AccessPoint {
    pub fn new(local: [u8; 6], station: [u8; 6], credential: SaeCredential) -> Self {
        let address = |octets| IndividualAddress::new(Eui48::new(octets)).unwrap();
        Self {
            responder: SaeResponder::new(
                std::boxed::Box::leak(std::boxed::Box::new(SaeRoom::EMPTY)),
                address(local),
                SaePolicy {
                    open: 9,
                    kept: NonZeroDuration::constant::<15_000_000>(),
                    token_period: SaeTokenPeriod::new(NonZeroDuration::constant::<60_000_000>()),
                },
            ),
            credential,
            tokens: SaeTokenKey::draw(&mut Draws(0)).unwrap(),
            station: address(station),
        }
    }

    /// Hear the station's Commit: the access point's, by the same method.
    pub fn commit(&mut self, status: StatusCode, body: &[u8]) -> SaeReply {
        assert!(matches!(
            self.responder.receive(
                Instant::EPOCH,
                SaeFrame {
                    peer: self.station,
                    heard: SequenceControl::from_bytes([0; 2]),
                    transaction: AuthenticationTransaction::SAE_COMMIT,
                    status,
                    body,
                },
                &self.tokens,
                &mut software(),
            ),
            SaeReceived::Taken
        ));
        let mut random = Draws(0x40);
        while let Some(operation) = self.responder.operation(&self.credential) {
            let completion = oer_portable_crypto_software_curve::run(operation);
            self.responder.completed(
                completion,
                Instant::EPOCH,
                SaeLent {
                    credential: &self.credential,
                    engines: &mut software(),
                    random: &mut random,
                },
            );
        }
        let reply = self.responder.reply().unwrap();
        assert_eq!(reply.status, status, "the access point's Commit");
        reply
    }

    /// Hear the station's Confirm, which verifies: what both share now, and
    /// the access point's Confirm.
    pub fn confirm(&mut self, body: &[u8]) -> (SaeAccepted, Vec<u8>) {
        let SaeReceived::Proven(proven) = self.responder.receive(
            Instant::EPOCH,
            SaeFrame {
                peer: self.station,
                heard: SequenceControl::from_bytes([0; 2]),
                transaction: AuthenticationTransaction::SAE_CONFIRM,
                status: StatusCode::SUCCESS,
                body,
            },
            &self.tokens,
            &mut software(),
        ) else {
            panic!("the station's Confirm verifies");
        };
        let accepted = proven.admitted();
        let reply = self.responder.reply().unwrap();
        assert_eq!(reply.status, StatusCode::SUCCESS);
        (accepted, reply.body.as_bytes().to_vec())
    }
}
