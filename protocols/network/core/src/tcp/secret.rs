//! Numbers nobody outside can compute: a connection's first sequence number
//! and its local port, a question's port and identifier.
//!
//! SOURCE: RFC 9293, 3.4.1 and RFC 6528, 3 for the sequence number; RFC 6056,
//! 3.3.3 (Algorithm 3) for the port; J.-P. Aumasson and D. J. Bernstein,
//! "SipHash: a fast short-input PRF", 2012, for the function.

use oer_portable_time_values::{Instant, Monotonic, NonZeroDomainDuration};
use oer_protocols_network_wire::tcp::SequenceNumber;

use crate::machine::Remote;
use crate::tcp::Pair;

/// The key of one core's life, 128 bits, which the image draws from its
/// entropy at each start.
///
/// Its `Debug` says nothing of it.
#[derive(Clone)]
pub struct Secret {
    key: [u64; 2],
}

impl core::fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("Secret")
    }
}

/// What a value is drawn for, so that a port tells nothing of a number.
#[derive(Clone, Copy)]
enum Purpose {
    Number,
    Port,
    Question,
}

impl Purpose {
    /// The low half of the message's second word.
    const fn word(self) -> u64 {
        match self {
            Self::Number => 0,
            Self::Port => 1,
            Self::Question => 2,
        }
    }
}

impl Secret {
    #[must_use]
    pub const fn new(key: [u64; 2]) -> Self {
        Self { key }
    }

    /// ISN = M + F(pair, secret), where M goes on by one each 4 us (MUST-8,
    /// SHLD-1): a later connection of the same pair begins past an earlier
    /// one that sent less than 250 KB/s.
    pub(crate) const fn first_number(&self, now: Instant, pair: &Pair) -> SequenceNumber {
        const STEP: NonZeroDomainDuration<Monotonic> = NonZeroDomainDuration::constant::<4>();
        let clock = low(now.periods(STEP));
        SequenceNumber::new(low(self.of(pair, Purpose::Number)).wrapping_add(clock))
    }

    /// Where among the ports the search for a connection to `remote` begins.
    pub(crate) const fn port_offset(&self, pair: &Pair) -> u32 {
        let pair = Pair { port: 0, ..*pair };
        low(self.of(&pair, Purpose::Port))
    }

    /// The `nth` two numbers drawn for a question of a name: its port's and its
    /// identifier.
    pub(crate) const fn question(&self, nth: u64) -> (u16, u16) {
        let drawn = low(siphash_2_4(&self.key, [nth, Purpose::Question.word()]));
        // The masks are the casts' proof.
        ((drawn >> 16 & 0xFFFF) as u16, (drawn & 0xFFFF) as u16)
    }

    /// SipHash-2-4 of `pair` and `purpose`, two words of eight octets.
    const fn of(&self, pair: &Pair, purpose: Purpose) -> u64 {
        let Pair {
            local,
            port,
            remote:
                Remote {
                    address,
                    port: remote_port,
                },
        } = pair;
        let purpose = purpose.word();
        siphash_2_4(
            &self.key,
            [
                (local.bits() as u64) << 32 | address.bits() as u64,
                (*port as u64) << 48 | (*remote_port as u64) << 32 | purpose,
            ],
        )
    }
}

/// The low half of `word`: the mask is the cast's proof.
const fn low(word: u64) -> u32 {
    (word & 0xFFFF_FFFF) as u32
}

/// SipHash with two rounds a word and four at the end, of a message of
/// sixteen octets: its two words, and the word that says its length.
const fn siphash_2_4(key: &[u64; 2], message: [u64; 2]) -> u64 {
    const LENGTH: u64 = 16 << 56;
    let [k0, k1] = *key;
    let mut v = [
        k0 ^ 0x736f_6d65_7073_6575,
        k1 ^ 0x646f_7261_6e64_6f6d,
        k0 ^ 0x6c79_6765_6e65_7261,
        k1 ^ 0x7465_6462_7974_6573,
    ];
    let [m0, m1] = message;
    v = absorb(v, m0);
    v = absorb(v, m1);
    v = absorb(v, LENGTH);
    let [v0, v1, v2, v3] = v;
    v = round(round(round(round([v0, v1, v2 ^ 0xFF, v3]))));
    let [v0, v1, v2, v3] = v;
    v0 ^ v1 ^ v2 ^ v3
}

const fn absorb([v0, v1, v2, v3]: [u64; 4], word: u64) -> [u64; 4] {
    let [v0, v1, v2, v3] = round(round([v0, v1, v2, v3 ^ word]));
    [v0 ^ word, v1, v2, v3]
}

const fn round([mut v0, mut v1, mut v2, mut v3]: [u64; 4]) -> [u64; 4] {
    v0 = v0.wrapping_add(v1);
    v1 = v1.rotate_left(13) ^ v0;
    v0 = v0.rotate_left(32);
    v2 = v2.wrapping_add(v3);
    v3 = v3.rotate_left(16) ^ v2;
    v0 = v0.wrapping_add(v3);
    v3 = v3.rotate_left(21) ^ v0;
    v2 = v2.wrapping_add(v1);
    v1 = v1.rotate_left(17) ^ v2;
    v2 = v2.rotate_left(32);
    [v0, v1, v2, v3]
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use oer_protocols_network_wire::address::Ipv4Address;

    /// The standard library's SipHash-2-4, another writing of the paper.
    #[test]
    fn the_function_is_siphash_2_4() {
        #[expect(deprecated, reason = "the one SipHash-2-4 the library names")]
        fn reference(key: &[u64; 2], message: [u64; 2]) -> u64 {
            use core::hash::{Hasher, SipHasher};
            let mut hasher = SipHasher::new_with_keys(key[0], key[1]);
            for word in message {
                hasher.write(&word.to_le_bytes());
            }
            hasher.finish()
        }
        let mut word = 0x0706_0504_0302_0100_u64;
        for _ in 0..200 {
            let key = [word, word.rotate_left(23) ^ 0x55];
            let message = [word.wrapping_mul(0x9E37_79B9_7F4A_7C15), !word];
            assert_eq!(siphash_2_4(&key, message), reference(&key, message));
            word = siphash_2_4(&key, message);
        }
    }

    fn pair(port: u16, remote: u16) -> Pair {
        Pair {
            local: Ipv4Address::new([192, 0, 2, 1]),
            port,
            remote: Remote {
                address: Ipv4Address::new([192, 0, 2, 2]),
                port: remote,
            },
        }
    }

    /// The clock runs under a number that differs by pair and by key.
    #[test]
    fn a_first_number_follows_the_clock_and_hides_the_rest() {
        let secret = Secret::new([1, 2]);
        let at = |secret: &Secret, micros, pair: &Pair| {
            secret
                .first_number(Instant::from_micros(micros), pair)
                .get()
        };
        let one = pair(50_000, 80);
        let start = at(&secret, 0, &one);
        assert_eq!(at(&secret, 4_000_000, &one), start.wrapping_add(1_000_000));
        assert_eq!(at(&secret, 4 << 32, &one), start);
        assert_ne!(at(&secret, 0, &pair(50_001, 80)), start);
        assert_ne!(at(&secret, 0, &pair(50_000, 81)), start);
        assert_ne!(at(&Secret::new([1, 3]), 0, &one), start);
        assert_eq!(std::format!("{secret:?}"), "Secret");
    }

    /// The offset is of the remote alone: the local port is what is sought.
    #[test]
    fn a_port_offset_is_the_remotes() {
        let secret = Secret::new([1, 2]);
        let offset = secret.port_offset(&pair(1, 80));
        assert_eq!(secret.port_offset(&pair(2, 80)), offset);
        assert_ne!(secret.port_offset(&pair(1, 81)), offset);
    }
}
