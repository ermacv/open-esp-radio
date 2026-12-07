//! Compile-time SRAM budgets for the largest PHY transitions.

use core::mem::size_of;

use crate::{
    PhyState,
    calibration::{baseband::PhyBbInitTransition, registration::PhyRegisterTransition},
};

// These are reviewed RV32 budgets, rounded above the 1.97.1 layouts rather
// than snapshots of compiler-selected padding. A transition that crosses a
// boundary must be split or receive an explicit SRAM-budget review.
//
// These ceilings are rounded above the reviewed RV32 layouts; they prevent
// a return to an opaque 508-byte state without making compiler padding part
// of the API.
const PHY_STATE_LIMIT: usize = 384;
const PHY_REGISTER_TRANSITION_LIMIT: usize = 2_560;
const PHY_BB_INIT_TRANSITION_LIMIT: usize = 1_600;

const _: () = {
    if size_of::<PhyState>() > PHY_STATE_LIMIT
        || size_of::<PhyRegisterTransition>() > PHY_REGISTER_TRANSITION_LIMIT
        || size_of::<PhyBbInitTransition>() > PHY_BB_INIT_TRANSITION_LIMIT
    {
        panic!("a PHY state outgrew its size limit");
    }
};
