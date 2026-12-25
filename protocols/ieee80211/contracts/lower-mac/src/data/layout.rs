//! The two bundles of an installation's rights and the layout that names
//! them: one an interface. A layout is a tuple of one or two interface
//! layouts ([`InterfaceLayout`]), at most one a role ([`RadioLayout`]);
//! its mint gives the interfaces' bundles.

use core::marker::PhantomData;

use oer_portable_values_bounded::Index;

use super::{AgreementAt, AgreementSlot, GroupAt, GroupSlot, PairwiseAt, PairwiseSlot, ReceiveOff};
use crate::life::{MintSeal, sealed};
use crate::{InterfaceRole, VifRole};

/// The rights of one interface of the role `I`, all empty: `PAIRWISE`
/// pairwise key places, its group key slots, its receive agreements' slots
/// and its receive rule, off. Whole, it is the proof that the interface is
/// taken down in the hardware: its keys removed, its agreements ended, its
/// address and receive rule cleared, its TSF stopped. A retirement takes it.
#[must_use = "an interface's rights each have one holder"]
#[derive(Debug)]
pub struct InterfaceRights<
    'id,
    I: InterfaceRole,
    const PAIRWISE: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
> {
    /// The pairwise key places.
    pub pairwise: [PairwiseSlot<'id, I>; PAIRWISE],
    /// The group key slots.
    pub groups: [GroupSlot<'id, I>; GROUPS],
    /// The receive agreements' slots.
    pub agreements: [AgreementSlot<'id, I>; AGREEMENTS],
    /// The receive rule, off.
    pub receive: ReceiveOff<'id, I>,
    /// Its TSF, stopped, of an interface that has one of its own.
    pub tsf: I::Tsf<'id>,
}

/// The layout of one interface: its role `I` and its counts.
pub struct InterfaceLayout<I, const PAIRWISE: usize, const GROUPS: usize, const AGREEMENTS: usize>(
    PhantomData<fn() -> I>,
);

/// How many places of each kind an interface has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InterfaceCounts {
    /// Its pairwise key places.
    pub pairwise: usize,
    /// Its group key slots.
    pub groups: usize,
    /// Its receive agreements' slots.
    pub agreements: usize,
}

/// The counts of a layout, by role: what a port holds against its hardware's tables as it is
/// built.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LayoutCounts {
    /// The station's, in a layout with one.
    pub station: Option<InterfaceCounts>,
    /// The access point's, in a layout with one.
    pub access_point: Option<InterfaceCounts>,
}

impl LayoutCounts {
    /// The counts of the interface `counts` of `role` beside those of `self`.
    const fn with(self, role: VifRole, counts: InterfaceCounts) -> Self {
        match role {
            VifRole::Station => Self {
                station: Some(counts),
                ..self
            },
            VifRole::AccessPoint => Self {
                access_point: Some(counts),
                ..self
            },
        }
    }

    const NONE: Self = Self {
        station: None,
        access_point: None,
    };
}

/// One member of a layout: an interface's layout. Only this crate
/// implements it ([`InterfaceLayout`]).
pub trait Member: sealed::Sealed {
    /// The interface's role.
    type Role: InterfaceRole;
    /// The interface's rights.
    type Rights<'id>;
    /// How many places it has.
    const COUNTS: InterfaceCounts;
    /// Build them, for the installation's mint alone.
    fn mint<'id>(seal: MintSeal) -> Self::Rights<'id>;
}

impl<I, const PAIRWISE: usize, const GROUPS: usize, const AGREEMENTS: usize> sealed::Sealed
    for InterfaceLayout<I, PAIRWISE, GROUPS, AGREEMENTS>
{
}

impl<I, const PAIRWISE: usize, const GROUPS: usize, const AGREEMENTS: usize>
    InterfaceLayout<I, PAIRWISE, GROUPS, AGREEMENTS>
{
    /// An interface's places are counted in a byte: evaluated by its mint,
    /// a layout of more does not build.
    pub const CHECKED: () = if PAIRWISE > u8::MAX as usize
        || GROUPS > u8::MAX as usize
        || AGREEMENTS > u8::MAX as usize
    {
        panic!("an interface's places are counted in a byte")
    };
}

impl<I: InterfaceRole, const PAIRWISE: usize, const GROUPS: usize, const AGREEMENTS: usize> Member
    for InterfaceLayout<I, PAIRWISE, GROUPS, AGREEMENTS>
{
    type Role = I;
    type Rights<'id> = InterfaceRights<'id, I, PAIRWISE, GROUPS, AGREEMENTS>;
    const COUNTS: InterfaceCounts = InterfaceCounts {
        pairwise: PAIRWISE,
        groups: GROUPS,
        agreements: AGREEMENTS,
    };

    fn mint<'id>(seal: MintSeal) -> Self::Rights<'id> {
        const { Self::CHECKED };
        let MintSeal(()) = seal;
        InterfaceRights {
            tsf: I::tsf(MintSeal(())),
            pairwise: Index::<PAIRWISE>::array().map(|index| PairwiseSlot {
                at: PairwiseAt::at(index),
                brand: PhantomData,
                interface: PhantomData,
            }),
            groups: Index::<GROUPS>::array().map(|index| GroupSlot {
                at: GroupAt::at(index),
                brand: PhantomData,
                interface: PhantomData,
            }),
            agreements: Index::<AGREEMENTS>::array().map(|index| AgreementSlot {
                at: AgreementAt::at(index),
                brand: PhantomData,
                interface: PhantomData,
            }),
            receive: ReceiveOff {
                brand: PhantomData,
                interface: PhantomData,
            },
        }
    }
}

/// The interfaces of an installation: a closed set, a tuple of one or two
/// interface layouts with at most one of a role, which its mint checks at
/// build. Only this crate implements it.
pub trait Interfaces: sealed::Sealed {
    /// The interfaces' rights: one bundle for one interface, a tuple of
    /// them for two, branded with the installation.
    type Rights<'id>;
    /// The one check of the set, evaluated where it is named (its mint):
    /// its members are of distinct roles. A set with two interfaces of one
    /// role does not build.
    const CHECKED: ();
    /// How many places each has.
    const COUNTS: LayoutCounts;
    /// Build the rights, for the installation's mint alone.
    fn mint<'id>(seal: MintSeal) -> Self::Rights<'id>;
}

/// The layout of an installation: its interfaces `M`.
pub struct RadioLayout<M>(PhantomData<fn() -> M>);

/// The layout of an installation ([`RadioLayout`]). Only this crate
/// implements it, and only its installation's mint calls [`Self::mint`]:
/// it takes a seal no other crate can make. A port serves the layouts its
/// `RadioPort` is implemented for.
pub trait Layout: sealed::Sealed {
    /// The rights: its interfaces' (one bundle for one interface, a tuple
    /// of them for more), branded with the installation.
    type Rights<'id>;
    /// The checks of the layout, evaluated where it is named (its mint):
    /// its interfaces' ([`Interfaces::CHECKED`]).
    const CHECKED: ();
    /// How many places its interfaces have: a port refuses a layout that its hardware has no
    /// room for as it is built.
    const COUNTS: LayoutCounts;
    /// Build the rights, for the installation's mint alone.
    fn mint<'id>(seal: MintSeal) -> Self::Rights<'id>;
}

impl<M: Interfaces> sealed::Sealed for RadioLayout<M> {}

impl<M: Interfaces> Layout for RadioLayout<M> {
    type Rights<'id> = M::Rights<'id>;
    const CHECKED: () = M::CHECKED;
    const COUNTS: LayoutCounts = M::COUNTS;

    fn mint<'id>(seal: MintSeal) -> Self::Rights<'id> {
        const { Self::CHECKED };
        M::mint(seal)
    }
}

/// The rights of an installation of the layout `L`.
pub type LayoutRights<'id, L> = <L as Layout>::Rights<'id>;

/// Two members are of one role: no layout has two interfaces of a role.
/// Every pair of roles is named, so a new role does not build until its
/// pairs are.
const fn one_role(first: VifRole, second: VifRole) -> bool {
    match (first, second) {
        (VifRole::Station, VifRole::Station) | (VifRole::AccessPoint, VifRole::AccessPoint) => true,
        (VifRole::Station, VifRole::AccessPoint) | (VifRole::AccessPoint, VifRole::Station) => {
            false
        }
    }
}

impl<A: Member> sealed::Sealed for (A,) {}
impl<A: Member, B: Member> sealed::Sealed for (A, B) {}

impl<A: Member> Interfaces for (A,) {
    type Rights<'id> = A::Rights<'id>;
    const CHECKED: () = ();
    const COUNTS: LayoutCounts = LayoutCounts::NONE.with(A::Role::ROLE, A::COUNTS);

    fn mint<'id>(seal: MintSeal) -> Self::Rights<'id> {
        A::mint(seal)
    }
}

impl<A: Member, B: Member> Interfaces for (A, B) {
    type Rights<'id> = (A::Rights<'id>, B::Rights<'id>);
    const CHECKED: () = if one_role(A::Role::ROLE, B::Role::ROLE) {
        panic!("a layout has at most one interface of a role")
    };
    const COUNTS: LayoutCounts = LayoutCounts::NONE
        .with(A::Role::ROLE, A::COUNTS)
        .with(B::Role::ROLE, B::COUNTS);

    fn mint<'id>(seal: MintSeal) -> Self::Rights<'id> {
        const { Self::CHECKED };
        let MintSeal(()) = seal;
        (A::mint(MintSeal(())), B::mint(MintSeal(())))
    }
}
