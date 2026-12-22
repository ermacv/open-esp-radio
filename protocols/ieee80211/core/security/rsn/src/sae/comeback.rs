//! The anti-clogging tokens of an access point: what a station echoes in its
//! Commit to show that it receives at the address it sends from.
//!
//! Received bytes reach [`SaeComebackTokens::check`]; nothing here panics on
//! them.

use zeroize::Zeroizing;

use super::{ConditionallySelectable, ConstantTimeEq, Eui48, Zeroize, ZeroizeOnDrop, hmac_sha256};
use oer_portable_crypto::random::{RandomRefused, RandomSource};
use oer_portable_time::{Duration, Instant};
use oer_protocols_ieee80211_wire::sae::SAE_ANTI_CLOGGING_TOKEN_LEN;

/// Seconds an access point keeps one comeback-token key.
const COMEBACK_KEY_LIFETIME: Duration = Duration::from_secs(60);

/// The anti-clogging tokens an access point issues and checks.
///
/// A token is a big-endian index followed by the tail of
/// HMAC-SHA256(key, station address || index); a table indexed by the first
/// octet of HMAC-SHA256(key, station address) holds each station's pending
/// index, and a checked token invalidates it. The key is redrawn when a token
/// is issued more than 60 seconds after the last draw. The vendor passes its
/// index counter by value, so its counter never advances and every newly
/// pending index is 1.
///
/// SOURCE: ESP-IDF `7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe`
/// `components/wpa_supplicant/src/ap/comeback_token.c`
/// (`auth_build_token_req`, `check_comeback_token`, `comeback_token_hash`).
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SaeComebackTokens {
    key: Key,
    /// The index pending in each slot under the key; zero is none.
    pending: [u16; 256],
}

#[derive(Zeroize, ZeroizeOnDrop)]
enum Key {
    /// No token was issued.
    None,
    Drawn([u8; 32], #[zeroize(skip)] Instant),
}

impl SaeComebackTokens {
    pub const fn new() -> Self {
        Self {
            key: Key::None,
            pending: [0; 256],
        }
    }

    /// The token a Commit of `station` is asked to carry, under a key drawn
    /// from `random` when the present one is missing or older than 60 seconds.
    ///
    /// # Errors
    ///
    /// The source gave no key: nothing changed.
    pub fn issue<R: RandomSource>(
        &mut self,
        station: Eui48,
        now: Instant,
        random: &mut R,
    ) -> Result<[u8; SAE_ANTI_CLOGGING_TOKEN_LEN], RandomRefused> {
        let key = match &self.key {
            Key::Drawn(key, drawn)
                if now.saturating_duration_since(*drawn) <= COMEBACK_KEY_LIFETIME =>
            {
                Zeroizing::new(*key)
            }
            Key::Drawn(..) | Key::None => {
                let mut key = Zeroizing::new([0; 32]);
                random.fill(key.as_mut_slice())?;
                self.key = Key::Drawn(*key, now);
                self.pending = [0; 256];
                key
            }
        };
        let (slot, pending) = self.pending_index(&key, station);
        let pending = u16::conditional_select(&pending, &1, pending.ct_eq(&0));
        self.set_pending(slot, pending);
        let index = TokenIndex::of(pending).to_bytes();
        let mut token = hmac_sha256(key.as_slice(), &[station.as_octets(), &index]);
        for (target, source) in token.iter_mut().zip(index) {
            *target = source;
        }
        Ok(token)
    }

    /// `station`'s pending index, in the slot of the first octet of
    /// HMAC-SHA256(key, station address).
    fn pending_index(&self, key: &[u8; 32], station: Eui48) -> (u8, u16) {
        let [first, ..] = hmac_sha256(key, &[station.as_octets()]);
        let pending = self
            .pending
            .iter()
            .zip(0_u8..=u8::MAX)
            .fold(0, |value, (pending, slot)| {
                u16::conditional_select(&value, pending, slot.ct_eq(&first))
            });
        (first, pending)
    }

    fn set_pending(&mut self, selected: u8, value: u16) {
        for (pending, slot) in self.pending.iter_mut().zip(0_u8..=u8::MAX) {
            pending.conditional_assign(&value, slot.ct_eq(&selected));
        }
    }

    /// Whether `token` is the one pending for `station`; a valid token is
    /// consumed.
    pub fn check(&mut self, station: Eui48, token: &[u8]) -> bool {
        let key = match &self.key {
            Key::None => return false,
            Key::Drawn(key, _) => Zeroizing::new(*key),
        };
        let Some((index_bytes, tail)) = token.split_first_chunk::<2>() else {
            return false;
        };
        if token.len() != SAE_ANTI_CLOGGING_TOKEN_LEN {
            return false;
        }
        let mac = hmac_sha256(key.as_slice(), &[station.as_octets(), index_bytes]);
        let [_, _, mac_tail @ ..] = &mac;
        let (slot, pending) = self.pending_index(&key, station);
        if pending == 0 || TokenIndex::from_bytes(*index_bytes).value() != pending {
            return false;
        }
        if !bool::from(mac_tail.ct_eq(tail)) {
            return false;
        }
        self.set_pending(slot, 0);
        true
    }
}

impl Default for SaeComebackTokens {
    fn default() -> Self {
        Self::new()
    }
}

impl core::fmt::Debug for SaeComebackTokens {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("SaeComebackTokens(<redacted>)")
    }
}

oer_portable_wire::bitfield! {
    /// An anti-clogging token's first two octets: its pending index,
    /// big-endian, as this crate's tokens carry it.
    struct TokenIndex[2] (big) {
        value, with_value: {u16} = 0..16;
    }
}

impl TokenIndex {
    const fn of(value: u16) -> Self {
        Self::from_bytes([0; 2]).with_value(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATION: Eui48 = Eui48::new([2, 0, 0, 0, 0, 7]);

    /// A source of one octet, or a spent one.
    struct Fixed(Option<u8>);

    impl RandomSource for Fixed {
        fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
            octets.fill(self.0.ok_or(RandomRefused)?);
            Ok(())
        }
    }

    const fn at(micros: u64) -> Instant {
        Instant::from_micros(micros)
    }

    #[test]
    fn a_comeback_token_is_bound_to_its_station_and_used_once() {
        let station = STATION;
        let mut tokens = SaeComebackTokens::new();
        let token = tokens
            .issue(station, at(1_000), &mut Fixed(Some(0x42)))
            .unwrap();
        assert_eq!(token[..2], [0, 1]);
        assert_eq!(
            tokens.issue(station, at(2_000), &mut Fixed(None)).unwrap(),
            token
        );
        assert!(!tokens.check(Eui48::new([2, 0, 0, 0, 0, 8]), &token));
        let mut forged = token;
        forged[31] ^= 1;
        assert!(!tokens.check(station, &forged));
        assert!(tokens.check(station, &token));
        assert!(!tokens.check(station, &token));

        let reissued = tokens
            .issue(station, at(70_000_000), &mut Fixed(Some(0x43)))
            .unwrap();
        assert_ne!(reissued, token);
        assert!(tokens.check(station, &reissued));
    }

    /// Without a key there is no token, and the next draw may give one.
    #[test]
    fn a_refused_draw_issues_no_token_and_changes_nothing() {
        let mut tokens = SaeComebackTokens::new();
        assert_eq!(
            tokens.issue(STATION, at(0), &mut Fixed(None)),
            Err(RandomRefused)
        );
        let token = tokens
            .issue(STATION, at(0), &mut Fixed(Some(0x42)))
            .unwrap();
        assert_eq!(
            tokens.issue(STATION, at(61_000_000), &mut Fixed(None)),
            Err(RandomRefused)
        );
        assert!(tokens.check(STATION, &token));
    }

    #[test]
    fn every_comeback_slot_is_updated_without_affecting_another_slot() {
        let mut tokens = SaeComebackTokens::new();
        for slot in 0_u8..=u8::MAX {
            tokens.set_pending(slot, u16::from(slot) + 1);
        }
        for (pending, slot) in tokens.pending.iter().zip(0_u8..=u8::MAX) {
            assert_eq!(*pending, u16::from(slot) + 1);
        }
        tokens.set_pending(0, 0);
        tokens.set_pending(255, 0);
        assert_eq!(tokens.pending[0], 0);
        assert_eq!(tokens.pending[255], 0);
        assert_eq!(tokens.pending[1], 2);
        assert_eq!(tokens.pending[254], 255);
    }

    /// A token naming another index than the station's pending one is refused,
    /// even with a valid MAC for that index.
    #[test]
    fn a_comeback_token_of_another_index_is_refused() {
        let station = STATION;
        let key = [0x42; 32];
        let mut tokens = SaeComebackTokens::new();
        let token = tokens
            .issue(station, at(1_000), &mut Fixed(Some(0x42)))
            .unwrap();
        assert_eq!(token[..2], [0, 1]);
        let other_index = [0, 2];
        let mac = hmac_sha256(&key, &[station.as_octets(), &other_index]);
        let mut other = token;
        other[..2].copy_from_slice(&other_index);
        other[2..].copy_from_slice(&mac[2..]);
        assert!(!tokens.check(station, &other));
        assert!(tokens.check(station, &token));
    }

    #[test]
    fn comeback_tokens_wipe_and_redact_debug() {
        fn wipes_on_drop<T: ZeroizeOnDrop>() {}
        wipes_on_drop::<SaeComebackTokens>();
        let mut comeback = SaeComebackTokens::new();
        comeback
            .issue(STATION, Instant::EPOCH, &mut Fixed(Some(0x42)))
            .unwrap();
        assert_eq!(
            std::format!("{comeback:?}"),
            "SaeComebackTokens(<redacted>)"
        );
        comeback.zeroize();
        assert!(matches!(comeback.key, Key::Drawn(key, _) if key == [0; 32]));
    }
}
