//! The two operations that are many multiplications modulo p, written once
//! over an engine's one: the point a value is mapped to ([`Mapping`]) and the
//! point of an x coordinate ([`Decompression`]).
//!
//! # What an engine gives
//!
//! One operation, the product of two elements ([`Modular`]). A sum and a
//! difference are a loop over the octets and need no engine; a root and an
//! inverse are products.
//!
//! # One power gives a root and an inverse
//!
//! p is 3 modulo 4. Let a = N D^3 and r = a^((p - 3) / 4). Then r^2 a is 1 or
//! -1, as N / D has a root or has none, so that with t = r N D^2
//! - y = r N D is that root, or y^2 = -N / D;
//! - r t is 1 / D, or its opposite, and y t is N, or its opposite: by the one
//!   sign.
//!
//! So a map takes one power, no division and no second root: its second
//! candidate's root is the first one's times a constant.
//!
//! SOURCE: RFC 9380, F.2.1.2 (the root of a fraction by one power for a prime
//! of 3 modulo 4), and that 1 / D comes with it from r^2 a being the sign.
//!
//! # The same steps for every value
//!
//! The number of the turns and of the products is a constant of each
//! procedure ([`Mapping::TURNS`], [`Mapping::PRODUCTS`]). What differs (a
//! denominator of zero, which candidate has a root, the sign of y, whether
//! there is a point) is chosen by masks.
//!
//! # Turns
//!
//! A procedure is a state its owner turns: at most [`TURN_PRODUCTS`] products
//! a turn, and what is done between two of them is the owner's to say. Every
//! state erases itself on drop.

use oer_portable_values_bounded::Index;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use super::{Candidate, FieldElement, LEN, MAP_LEN, Mask, PRIME, Parity, Point, below_prime};
use crate::block::EngineStopped;

/// An engine's product modulo p.
pub trait Modular {
    /// `value` becomes its product with `by` modulo p, by the same steps for
    /// every two.
    ///
    /// # Errors
    ///
    /// The engine stopped, and `value` is whatever it left. The procedure
    /// that asked is over: its owner drops it.
    fn multiply(
        &mut self,
        value: &mut FieldElement,
        by: &FieldElement,
    ) -> Result<(), EngineStopped>;
}

/// How a procedure stands after a turn.
#[must_use = "turn it again until it ended"]
pub enum Turn<T> {
    Going,
    Ended(T),
}

/// The most products of one turn.
pub const TURN_PRODUCTS: usize = 8;

/// The coefficient b of the curve y^2 = x^3 - 3 x + b.
///
/// SOURCE: NIST SP 800-186, 3.2.1.3 (P-256).
const B: FieldElement = FieldElement([
    0x5a, 0xc6, 0x35, 0xd8, 0xaa, 0x3a, 0x93, 0xe7, 0xb3, 0xeb, 0xbd, 0x55, 0x76, 0x98, 0x86, 0xbc,
    0x65, 0x1d, 0x06, 0xb0, 0xcc, 0x53, 0xb0, 0xf6, 0x3b, 0xce, 0x3c, 0x3e, 0x27, 0xd2, 0x60, 0x4b,
]);

/// The opposite of the map's parameter z, which is -10.
///
/// SOURCE: IEEE Std 802.11-2020, 12.4.4.2.3 (Table 12-1, group 19).
const MINUS_Z: u8 = 10;

/// A root of [`MINUS_Z`] modulo p.
const ROOT_OF_MINUS_Z: FieldElement = FieldElement([
    0x25, 0xac, 0x71, 0xc3, 0x1e, 0x27, 0x64, 0x67, 0x36, 0x87, 0x03, 0x98, 0xae, 0x7f, 0x55, 0x4d,
    0x84, 0x72, 0xe0, 0x08, 0xb3, 0xaa, 0x2a, 0x49, 0xd3, 0x32, 0xcb, 0xd8, 0x1b, 0xcc, 0x3b, 0x80,
]);

/// 2^192: what the first [`MAP_LEN`] - 24 octets of a value count.
const HIGH: FieldElement = {
    let mut octets = [0; LEN];
    octets[LEN - 1 - HIGH_LEN] = 1;
    FieldElement(octets)
};

/// Octets of each half of a value: both halves are below p.
const HIGH_LEN: usize = MAP_LEN / 2;

/// The element `value`.
const fn small(value: u8) -> FieldElement {
    let mut octets = [0; LEN];
    octets[LEN - 1] = value;
    FieldElement(octets)
}

/// The product of `first` and `second`.
fn product(
    by: &mut impl Modular,
    first: &FieldElement,
    second: &FieldElement,
) -> Result<FieldElement, EngineStopped> {
    let mut value = first.duplicate();
    by.multiply(&mut value, second)?;
    Ok(value)
}

/// Three times `value`.
fn three(value: &FieldElement) -> FieldElement {
    value.plus(value).plus(value)
}

/// The powers of the base the chain keeps at a time.
const KEPT: usize = 4;

/// A link of the chain: square so often, then multiply by the power kept in
/// `by`, and keep what came of it in `keep`.
struct Link {
    squarings: u8,
    by: Index<KEPT>,
    keep: Option<Index<KEPT>>,
}

/// A link whose product is read by the next link alone.
const fn link<const BY: usize>(squarings: u8) -> Link {
    Link {
        squarings,
        by: Index::constant::<BY>(),
        keep: None,
    }
}

/// A link whose product is kept in `KEEP`.
const fn kept<const BY: usize, const KEEP: usize>(squarings: u8) -> Link {
    Link {
        squarings,
        by: Index::constant::<BY>(),
        keep: Some(Index::constant::<KEEP>()),
    }
}

/// The links of (p - 3) / 4 = 2^254 - 2^222 + 2^190 + 2^94 - 1, whose bits
/// are 32 ones, 31 zeros, a one, 96 zeros and 94 ones. The place 0 has the
/// base; the first seven links make the base to a number of as many ones as
/// each says.
const CHAIN: [Link; 11] = [
    // 2 ones, and 3.
    kept::<0, 1>(1),
    kept::<0, 2>(1),
    // 6, 12 and 15.
    kept::<2, 3>(3),
    link::<3>(6),
    kept::<2, 2>(3),
    // 30 and 32.
    kept::<2, 2>(15),
    kept::<1, 1>(2),
    // The one after 31 zeros; 96 zeros and 32 ones; 32 ones; 30 ones.
    link::<0>(32),
    link::<1>(128),
    link::<1>(32),
    link::<2>(30),
];

/// The products of [`Raising`]: every squaring, and one a link.
const POWER_PRODUCTS: usize = {
    let mut products = 0;
    let mut links: &[Link] = &CHAIN;
    while let [link, rest @ ..] = links {
        products += link.squarings as usize + 1;
        links = rest;
    }
    products
};

/// The turns of [`Raising`], each full.
const POWER_TURNS: usize = {
    if !POWER_PRODUCTS.is_multiple_of(TURN_PRODUCTS) {
        panic!("every turn of the power is full");
    }
    POWER_PRODUCTS / TURN_PRODUCTS
};

/// A base being raised to (p - 3) / 4.
#[derive(ZeroizeOnDrop)]
struct Raising {
    /// What the links before kept: a place no link wrote is zero, and the
    /// chain reads none such.
    kept: [FieldElement; KEPT],
    power: FieldElement,
    /// The link it is in, and the squarings of it that are done.
    #[zeroize(skip)]
    link: Index<{ CHAIN.len() }>,
    #[zeroize(skip)]
    squared: u8,
}

impl Raising {
    fn new(base: FieldElement) -> Self {
        let mut kept = [const { FieldElement::ZERO }; KEPT];
        *Index::constant::<0>().slot(&mut kept) = base.duplicate();
        Self {
            kept,
            power: base,
            link: Index::constant::<0>(),
            squared: 0,
        }
    }

    /// One turn. Its end is the power, and its owner leaves it then.
    fn turn(&mut self, by: &mut impl Modular) -> Result<Turn<FieldElement>, EngineStopped> {
        for _ in 0..TURN_PRODUCTS {
            let Link {
                squarings,
                by: kept,
                keep,
            } = self.link.entry(&CHAIN);
            if self.squared < *squarings {
                let again = self.power.duplicate();
                by.multiply(&mut self.power, &again)?;
                self.squared = self.squared.wrapping_add(1);
                continue;
            }
            by.multiply(&mut self.power, kept.entry(&self.kept))?;
            if let Some(keep) = keep {
                *keep.slot(&mut self.kept) = self.power.duplicate();
            }
            let Some(link) = self.link.next() else {
                return Ok(Turn::Ended(self.power.duplicate()));
            };
            self.link = link;
            self.squared = 0;
        }
        Ok(Turn::Going)
    }
}

/// The simplified SWU map of a value to a point of the curve.
///
/// SOURCE: IEEE Std 802.11-2020, 12.4.4.2.3 (Hash-to-curve generation of the
/// password element with ECC groups); RFC 9380, 6.6.2.
pub struct Mapping(MappingStage);

/// Each stage holds what this turn and the later ones read. u is the value
/// modulo p; x1 = N / d and x2 = z u^2 x1 are the map's two candidates.
enum MappingStage {
    Value(Zeroizing<[u8; MAP_LEN]>),
    /// The first candidate as a fraction, and its right side but for b.
    Fraction {
        base: MapBase,
        /// D, which is d^3.
        denominator: FieldElement,
        /// (N^2 - 3 d^2) N, and b times D is still to be added.
        numerator: FieldElement,
    },
    Raising {
        base: MapBase,
        side: RightSide,
        power: Raising,
    },
    /// The power is there.
    Raised {
        base: MapBase,
        side: RightSide,
        power: FieldElement,
    },
    Chosen(Chosen),
}

struct MapBase {
    u: FieldElement,
    /// z u^2.
    zu2: FieldElement,
    /// N of x1 = N / d.
    x_numerator: FieldElement,
    d2: FieldElement,
}

/// The right side of the curve's equation at x1 as a fraction N / D.
struct RightSide {
    numerator: FieldElement,
    /// N D, and N D^2.
    nd: FieldElement,
    nd2: FieldElement,
}

/// The candidate is chosen; y is the root at the first of the two.
#[derive(Zeroize, ZeroizeOnDrop)]
struct Chosen {
    u: FieldElement,
    zu2: FieldElement,
    first: Mask,
    x: FieldElement,
    y: FieldElement,
}

impl Mapping {
    /// The products of a map.
    pub const PRODUCTS: usize = 8 + 4 + POWER_PRODUCTS + 7 + 3;
    /// The turns of a map: two before the power and two after it.
    pub const TURNS: usize = 2 + POWER_TURNS + 2;

    /// The map of the number of `value`, most significant octet first, modulo
    /// p.
    pub fn new(value: &[u8; MAP_LEN]) -> Self {
        Self(MappingStage::Value(Zeroizing::new(*value)))
    }

    /// One turn. Its end is the point, which another turn gives again.
    ///
    /// # Errors
    ///
    /// The engine stopped, and the map is over.
    pub fn turn(&mut self, by: &mut impl Modular) -> Result<Turn<Point>, EngineStopped> {
        let next = match &mut self.0 {
            MappingStage::Value(value) => MapBase::of(value, by)?,
            MappingStage::Fraction {
                base,
                denominator,
                numerator,
            } => {
                let numerator = numerator.plus(&product(by, &B, denominator)?);
                let nd = product(by, &numerator, denominator)?;
                let nd2 = product(by, &nd, denominator)?;
                let power = Raising::new(product(by, &nd2, denominator)?);
                MappingStage::Raising {
                    base: base.duplicate(),
                    side: RightSide { numerator, nd, nd2 },
                    power,
                }
            }
            MappingStage::Raising { base, side, power } => match power.turn(by)? {
                Turn::Going => return Ok(Turn::Going),
                Turn::Ended(power) => MappingStage::Raised {
                    base: base.duplicate(),
                    side: side.duplicate(),
                    power,
                },
            },
            MappingStage::Raised { base, side, power } => {
                MappingStage::Chosen(Chosen::of(base, side, power, by)?)
            }
            MappingStage::Chosen(chosen) => return Ok(Turn::Ended(chosen.point(by)?)),
        };
        self.0 = next;
        Ok(Turn::Going)
    }
}

impl MapBase {
    /// The first turn, of eight products.
    fn of(value: &[u8; MAP_LEN], by: &mut impl Modular) -> Result<MappingStage, EngineStopped> {
        let (high, low) = halves(value);
        let u = product(by, &high, &HIGH)?.plus(&low);
        // z u^2, and z^2 u^4 + z u^2, which x1 = (-b / a) (1 + 1 / t) divides
        // by. For t of zero x1 is b / (z a).
        let minus_zu2 = {
            let square = product(by, &u, &u)?;
            const {
                if MINUS_Z != 2 * (2 * 2 + 1) {
                    panic!("z is -10");
                }
            }
            let five = square.plus(&square);
            let five = five.plus(&five).plus(&square);
            five.plus(&five)
        };
        let zu2 = FieldElement::ZERO.minus(&minus_zu2);
        let t = product(by, &zu2, &zu2)?.plus(&zu2);
        let x_numerator = product(by, &B, &t.plus(&small(1)))?;
        // a is -3: the denominator is -a t, or z a for t of zero.
        let mut d = three(&t);
        d.become_if(t.is(&FieldElement::ZERO), &const { small(3 * MINUS_Z) });
        let d2 = product(by, &d, &d)?;
        let denominator = product(by, &d2, &d)?;
        let square = product(by, &x_numerator, &x_numerator)?.minus(&three(&d2));
        let numerator = product(by, &square, &x_numerator)?;
        Ok(MappingStage::Fraction {
            base: Self {
                u,
                zu2,
                x_numerator,
                d2,
            },
            denominator,
            numerator,
        })
    }

    const fn duplicate(&self) -> Self {
        Self {
            u: self.u.duplicate(),
            zu2: self.zu2.duplicate(),
            x_numerator: self.x_numerator.duplicate(),
            d2: self.d2.duplicate(),
        }
    }
}

impl RightSide {
    const fn duplicate(&self) -> Self {
        Self {
            numerator: self.numerator.duplicate(),
            nd: self.nd.duplicate(),
            nd2: self.nd2.duplicate(),
        }
    }
}

/// The two halves of `value`, the more significant first.
fn halves(value: &[u8; MAP_LEN]) -> (FieldElement, FieldElement) {
    const {
        if 2 * HIGH_LEN != MAP_LEN || HIGH_LEN >= LEN {
            panic!("each half of a value is below p");
        }
    }
    let mut halves = (FieldElement::ZERO, FieldElement::ZERO);
    let mut octets = value.iter().rev();
    for half in [&mut halves.1, &mut halves.0] {
        for (to, octet) in half.0.iter_mut().rev().zip(octets.by_ref().take(HIGH_LEN)) {
            *to = *octet;
        }
    }
    halves
}

impl Chosen {
    /// The turn after the power r, of seven products: the root at x1 when it
    /// has one, the inverse of d, and with it the candidate.
    ///
    /// The inverse stands on r^2 a being 1 or -1, so on N not being zero. It
    /// never is: N of zero is a point of the curve whose y is zero, which is
    /// its own opposite, of order 2; and the order of the curve is odd.
    fn of(
        base: &MapBase,
        side: &RightSide,
        r: &FieldElement,
        by: &mut impl Modular,
    ) -> Result<Self, EngineStopped> {
        let y = product(by, r, &side.nd)?;
        let t = product(by, r, &side.nd2)?;
        let first = product(by, &y, &t)?.is(&side.numerator);
        // 1 / D or its opposite, and 1 / d = d^2 / D.
        let inverse = product(by, r, &t)?;
        let mut inverse = product(by, &inverse, &base.d2)?;
        let opposite = FieldElement::ZERO.minus(&inverse);
        inverse.become_if(first.not(), &opposite);
        let mut x = product(by, &base.x_numerator, &inverse)?;
        let second = product(by, &base.zu2, &x)?;
        x.become_if(first.not(), &second);
        Ok(Self {
            u: base.u.duplicate(),
            zu2: base.zu2.duplicate(),
            first,
            x,
            y,
        })
    }

    /// The last turn, of three products: the root at x2, which is y times
    /// the root of -z, z u^2 and u; and of y the sign that u has.
    fn point(&self, by: &mut impl Modular) -> Result<Point, EngineStopped> {
        let second = product(by, &self.y, &ROOT_OF_MINUS_Z)?;
        let second = product(by, &second, &self.zu2)?;
        let second = product(by, &second, &self.u)?;
        let mut y = self.y.duplicate();
        y.become_if(self.first.not(), &second);
        y.take_parity(self.u.parity());
        Ok(Point {
            x: self.x.duplicate(),
            y,
        })
    }
}

/// The point of an x coordinate, of the two the one whose y has a parity; or
/// none.
///
/// SOURCE: SEC 1, version 2.0, 2.3.4 (the name and the root); IEEE Std
/// 802.11-2020, 12.4.4.2.2 (the number has to be below p).
pub struct Decompression(DecompressionStage);

/// Each stage holds what this turn and the later ones read.
enum DecompressionStage {
    Number(Number),
    Raising {
        number: Number,
        /// The right side of the curve's equation at x.
        side: FieldElement,
        power: Raising,
    },
    Raised {
        number: Number,
        side: FieldElement,
        power: FieldElement,
    },
}

/// The x asked about.
#[derive(Zeroize, ZeroizeOnDrop)]
struct Number {
    /// The number modulo p.
    x: FieldElement,
    /// Whether it was below p.
    below: Mask,
    parity: u8,
}

impl Number {
    const fn duplicate(&self) -> Self {
        Self {
            x: self.x.duplicate(),
            below: self.below,
            parity: self.parity,
        }
    }
}

impl Decompression {
    /// The products of a point's search.
    pub const PRODUCTS: usize = 2 + POWER_PRODUCTS + 2;
    /// Its turns: one before the power and one after it.
    pub const TURNS: usize = 1 + POWER_TURNS + 1;

    /// The point whose x is the number of `x`, most significant octet first,
    /// and whose y has the parity `y`.
    pub fn new(x: &[u8; LEN], y: &Parity) -> Self {
        Self(DecompressionStage::Number(Number {
            x: FieldElement::reduced(x),
            below: below_prime(x),
            parity: y.0,
        }))
    }

    /// One turn. Its end is the point or none, which another turn gives again.
    ///
    /// # Errors
    ///
    /// The engine stopped, and the search is over.
    pub fn turn(&mut self, by: &mut impl Modular) -> Result<Turn<Candidate>, EngineStopped> {
        let next = match &mut self.0 {
            DecompressionStage::Number(number) => {
                let x = &number.x;
                let square = product(by, x, x)?.minus(&const { small(3) });
                let side = product(by, &square, x)?.plus(&B);
                DecompressionStage::Raising {
                    number: number.duplicate(),
                    power: Raising::new(side.duplicate()),
                    side,
                }
            }
            DecompressionStage::Raising {
                number,
                side,
                power,
            } => match power.turn(by)? {
                Turn::Going => return Ok(Turn::Going),
                Turn::Ended(power) => DecompressionStage::Raised {
                    number: number.duplicate(),
                    side: side.duplicate(),
                    power,
                },
            },
            DecompressionStage::Raised {
                number,
                side,
                power,
            } => {
                let mut y = product(by, power, side)?;
                let root = product(by, &y, &y)?.is(side);
                y.take_parity(number.parity);
                return Ok(Turn::Ended(Candidate {
                    x: number.x.duplicate(),
                    y,
                    is_point: number.below.and(root),
                }));
            }
        };
        self.0 = next;
        Ok(Turn::Going)
    }
}

const _: () = {
    // (p - 3) / 4 and p: the chain is of this prime.
    if PRIME[LEN - 1] & 3 != 3 {
        panic!("the power gives a root for a prime of 3 modulo 4");
    }
};

#[cfg(test)]
mod tests;
