//! The A extension on one hart: every access is alone, so an atomic one is a
//! load and a store with nothing between.
//!
//! SOURCE: <https://docs.riscv.org/reference/isa/unpriv/a-st-ext.html>.

use crate::memory::Fault;
use crate::{Attempt, Machine, Stop, Width, aligned};
use oer_analysis_riscv_decode::AmoOp;
use oer_portable_values_address_space::{Address, Image};

impl Machine {
    /// The word at `address`, which the hart reserves.
    pub(crate) fn load_reserved(&mut self, address: Address<Image>) -> Result<u32, Stop> {
        let value = self.word(address, Attempt::Load)?;
        self.reserved = Some(address);
        Ok(value)
    }

    /// Store `value` if `address` is the word reserved last; whether it failed.
    /// The reservation ends either way.
    pub(crate) fn store_conditional(
        &mut self,
        address: Address<Image>,
        value: u32,
    ) -> Result<bool, Stop> {
        self.word(address, Attempt::Store)?;
        if self.reserved.take() != Some(address) {
            return Ok(true);
        }
        self.put(address, value)?;
        Ok(false)
    }

    /// The word at `address`, which becomes `op` of it and `with`.
    pub(crate) fn atomic(
        &mut self,
        address: Address<Image>,
        op: AmoOp,
        with: u32,
    ) -> Result<u32, Stop> {
        let old = self.word(address, Attempt::Store)?;
        let signed = |choose: fn(i32, i32) -> i32| {
            choose(old.cast_signed(), with.cast_signed()).cast_unsigned()
        };
        self.put(
            address,
            match op {
                AmoOp::Swap => with,
                AmoOp::Add => old.wrapping_add(with),
                AmoOp::Xor => old ^ with,
                AmoOp::And => old & with,
                AmoOp::Or => old | with,
                AmoOp::Min => signed(i32::min),
                AmoOp::Max => signed(i32::max),
                AmoOp::Minu => old.min(with),
                AmoOp::Maxu => old.max(with),
            },
        )?;
        Ok(old)
    }

    fn word(&self, address: Address<Image>, attempt: Attempt) -> Result<u32, Stop> {
        aligned(address, Width::Word, attempt)?;
        match self.memory.load(address, Width::Word) {
            Some(Ok(value)) => Ok(value),
            Some(Err(Fault::Unwritten(address))) => Err(Stop::UnwrittenStack { address }),
            Some(Err(Fault::Unmapped(address))) => Err(Stop::Unmapped { address, attempt }),
            Some(Err(Fault::NotCode | Fault::ReadOnly)) => Err(Stop::Unmapped { address, attempt }),
            None => Err(Stop::AtomicOnBus { address }),
        }
    }

    fn put(&mut self, address: Address<Image>, value: u32) -> Result<(), Stop> {
        self.arrivals.clear();
        match self.memory.store(address, Width::Word, value) {
            Some(Ok(())) => {
                self.instructions.written(address, 4);
                Ok(())
            }
            Some(Err(Fault::ReadOnly)) => Err(Stop::ReadOnly { address }),
            Some(Err(Fault::Unmapped(_) | Fault::NotCode | Fault::Unwritten(_))) => {
                Err(Stop::Unmapped {
                    address,
                    attempt: Attempt::Store,
                })
            }
            None => Err(Stop::AtomicOnBus { address }),
        }
    }
}
