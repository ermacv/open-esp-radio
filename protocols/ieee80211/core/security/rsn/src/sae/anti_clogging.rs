//! The anti-clogging tokens of an access point: what a station echoes in its
//! Commit to show that it receives at the address it sends from.
//!
//! A token is the number of its period and an HMAC-SHA-256, cut to the rest of
//! the token, over the station's address and that number. The key is the
//! network's run's, drawn beside its group key, so a token is always issued;
//! the period's number is the step's time divided by the policy's period. A
//! token is good in its period and in the next one. The key is all that is
//! kept, and nothing is kept of a station.
//!
//! DEPARTURE: the token is this access point's own, and a station may use it
//! again while it is good. SOURCE: the vendor keeps a table of 256 pending
//! indexes, takes a token once and draws another key each minute (ESP-IDF
//! `7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe`
//! `components/wpa_supplicant/src/ap/comeback_token.c`). That is a state kept
//! for addresses that proved nothing yet, and it repeats what can be computed.
//! What a token must show is that its sender receives at its address (IEEE Std
//! 802.11-2020, 12.4.6, Anti-clogging tokens), and how it is made is the
//! access point's own affair: no station reads it. A single use bounds nothing
//! here either: a station whose Commit waits or was answered needs no token,
//! one address has one exchange, and one operation runs at a time. What is
//! left is that after an exchange that failed or gave way the next Commit
//! costs its sender one frame and not two; and a station whose Commit was lost
//! after its token was read may send it again. The owner's word, 2026-12-26.
//!
//! Received bytes reach [`SaeTokenKey::check`]; nothing here panics on them.

use zeroize::Zeroizing;

use super::{ConstantTimeEq, Eui48, Zeroize, ZeroizeOnDrop, hmac_sha256};
use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource};
use oer_portable_time_values::{Duration, Instant, Monotonic, NonZeroDomainDuration};
use oer_protocols_ieee80211_wire::sae::SAE_ANTI_CLOGGING_TOKEN_LEN;

/// How long a period of the tokens lasts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaeTokenPeriod(NonZeroDomainDuration<Monotonic>);

impl SaeTokenPeriod {
    /// Periods of `length`; `None` when it is no time.
    pub const fn new(length: Duration) -> Option<Self> {
        match NonZeroDomainDuration::new(length) {
            Some(length) => Some(Self(length)),
            None => None,
        }
    }

    /// The number of the period at `now`.
    const fn number(self, now: Instant) -> u64 {
        now.periods(self.0)
    }
}

oer_portable_values_wire::bitfield! {
    /// An anti-clogging token's first octets: the number of its period.
    struct PeriodField[8] (big) {
        number, with_number: {u64} = 0..64;
    }
}

/// A token is not the one its station was given, or no longer good.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaeTokenRefused;

/// The key of one run's tokens.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SaeTokenKey([u8; 32]);

impl SaeTokenKey {
    /// A fresh key of `random`.
    ///
    /// # Errors
    ///
    /// The source refused the draw.
    pub fn draw<R: RandomSource>(random: &mut R) -> Result<Self, RandomRefused> {
        let mut octets = Zeroizing::new([0; 32]);
        random.fill(octets.as_mut_slice())?;
        Ok(Self(*octets))
    }

    /// The token a Commit of `station` is asked to carry at `now`.
    pub fn issue(
        &self,
        station: Eui48,
        now: Instant,
        period: SaeTokenPeriod,
    ) -> [u8; SAE_ANTI_CLOGGING_TOKEN_LEN] {
        self.token(station, period.number(now))
    }

    fn token(&self, station: Eui48, number: u64) -> [u8; SAE_ANTI_CLOGGING_TOKEN_LEN] {
        let number = PeriodField::from_bytes([0; 8])
            .with_number(number)
            .to_bytes();
        let mut token = hmac_sha256(&self.0, &[station.as_octets(), &number]);
        for (target, source) in token.iter_mut().zip(number) {
            *target = source;
        }
        token
    }

    /// Take `token`, which `station` echoed at `now`.
    ///
    /// # Errors
    ///
    /// It was not given to `station` under this key, or not in this period or
    /// the last one.
    pub fn check(
        &self,
        station: Eui48,
        token: &[u8],
        now: Instant,
        period: SaeTokenPeriod,
    ) -> Result<(), SaeTokenRefused> {
        let number = token
            .first_chunk()
            .map(|field| PeriodField::from_bytes(*field).number())
            .filter(|number| matches!(period.number(now).checked_sub(*number), Some(0 | 1)))
            .ok_or(SaeTokenRefused)?;
        // Slices of two lengths are not equal.
        if self.token(station, number).as_slice().ct_eq(token).into() {
            Ok(())
        } else {
            Err(SaeTokenRefused)
        }
    }
}

impl core::fmt::Debug for SaeTokenKey {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("SaeTokenKey(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATION: Eui48 = Eui48::new([2, 0, 0, 0, 0, 7]);
    const PERIOD: SaeTokenPeriod = SaeTokenPeriod::new(Duration::from_secs(60)).unwrap();
    const MINUTE: u64 = 60_000_000;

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

    fn key(octet: u8) -> SaeTokenKey {
        SaeTokenKey::draw(&mut Fixed(Some(octet))).unwrap()
    }

    #[test]
    fn a_token_is_good_in_its_period_and_the_next_one() {
        let key = key(0x42);
        // Issued at the last moment of the third period.
        let token = key.issue(STATION, at(3 * MINUTE - 1), PERIOD);
        assert_eq!(token[..8], [0, 0, 0, 0, 0, 0, 0, 2]);
        for (now, expected) in [
            // Its period began before it was given: a station cannot have it
            // then, and it is good.
            (2 * MINUTE, Ok(())),
            (3 * MINUTE - 1, Ok(())),
            (3 * MINUTE, Ok(())),
            (4 * MINUTE - 1, Ok(())),
            (4 * MINUTE, Err(SaeTokenRefused)),
            (u64::MAX, Err(SaeTokenRefused)),
            // One of a later period is nobody's.
            (2 * MINUTE - 1, Err(SaeTokenRefused)),
        ] {
            // It is no state: it may be used again.
            for _ in 0..2 {
                assert_eq!(key.check(STATION, &token, at(now), PERIOD), expected);
            }
        }
    }

    #[test]
    fn a_token_is_its_station_s_and_its_key_s_and_each_octet_counts() {
        let token = key(0x42).issue(STATION, at(MINUTE), PERIOD);
        let check = |key: &SaeTokenKey, station, token: &[u8]| {
            key.check(station, token, at(MINUTE), PERIOD)
        };
        let key_of_run = key(0x42);
        assert_eq!(check(&key_of_run, STATION, &token), Ok(()));
        assert_eq!(
            check(&key_of_run, Eui48::new([2, 0, 0, 0, 0, 8]), &token),
            Err(SaeTokenRefused)
        );
        assert_eq!(check(&key(0x43), STATION, &token), Err(SaeTokenRefused));
        for octet in 0..token.len() {
            let mut forged = token;
            forged[octet] ^= 1;
            assert_eq!(
                check(&key_of_run, STATION, &forged),
                Err(SaeTokenRefused),
                "{octet}"
            );
        }
        for length in 0..token.len() {
            assert_eq!(
                check(&key_of_run, STATION, &token[..length]),
                Err(SaeTokenRefused)
            );
        }
        let mut longer = token.to_vec();
        longer.push(0);
        assert_eq!(check(&key_of_run, STATION, &longer), Err(SaeTokenRefused));
    }

    /// The number is under the MAC: it cannot be moved to the present.
    #[test]
    fn an_old_token_with_the_present_number_is_refused() {
        let key = key(0x42);
        let mut token = key.issue(STATION, at(0), PERIOD);
        let present = key.issue(STATION, at(9 * MINUTE), PERIOD);
        token[..8].copy_from_slice(&present[..8]);
        assert_eq!(
            key.check(STATION, &token, at(9 * MINUTE), PERIOD),
            Err(SaeTokenRefused)
        );
    }

    #[test]
    fn a_key_is_drawn_or_refused_and_a_period_is_a_time() {
        assert!(SaeTokenKey::draw(&mut Fixed(None)).is_err());
        assert_eq!(SaeTokenPeriod::new(Duration::ZERO), None);
    }

    #[test]
    fn a_token_key_wipes_and_redacts_debug() {
        fn wipes_on_drop<T: ZeroizeOnDrop>() {}
        wipes_on_drop::<SaeTokenKey>();
        let mut key = key(0x42);
        assert_eq!(std::format!("{key:?}"), "SaeTokenKey(<redacted>)");
        key.zeroize();
        assert_eq!(key.0, [0; 32]);
    }
}
