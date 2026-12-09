//! A run's control lent to a record walk: the first failure of a
//! checkpoint or of the sink is kept and ends the walk.
use oer_tools_analysis_riscv_model::*;
use std::cell::RefCell;

pub(crate) struct Meter<'a> {
    control: RefCell<&'a mut Work>,
    error: RefCell<Option<Error>>,
}
impl<'a> Meter<'a> {
    pub fn new(control: &'a mut Work) -> Self {
        Self {
            control: RefCell::new(control),
            error: RefCell::new(None),
        }
    }
    pub fn checkpoint(&self, units: u64) -> Result<()> {
        if let Some(error) = self.error.borrow().as_ref() {
            return Err(error.clone());
        }
        match self.control.borrow_mut().checkpoint(units) {
            Ok(()) => Ok(()),
            Err(error) => {
                *self.error.borrow_mut() = Some(error.clone());
                Err(error)
            }
        }
    }
    pub fn position(&self) -> RunPosition {
        self.control.borrow().position()
    }
    pub fn set_position(&self, position: RunPosition) {
        self.control.borrow_mut().set_position(position);
    }
    pub fn with_control<T>(&self, f: impl FnOnce(&mut Work) -> Result<T>) -> Result<T> {
        let result = f(&mut self.control.borrow_mut());
        if let Err(error) = &result {
            *self.error.borrow_mut() = Some(error.clone());
        }
        result
    }
    pub fn copy(&self, bytes: &[u8]) -> Result<Vec<u8>> {
        let mut output = Vec::new();
        output.try_reserve_exact(bytes.len()).map_err(|_| {
            Error::new(
                ErrorCode::ResourceLimited,
                "host allocation refused name buffer",
            )
        })?;
        for chunk in bytes.chunks(WORK_BLOCK) {
            self.checkpoint(1)?;
            output.extend_from_slice(chunk);
        }
        Ok(output)
    }
    pub fn finish<T>(&self, value: Result<T>) -> Result<T> {
        match self.error.borrow_mut().take() {
            Some(error) => Err(error),
            None => value,
        }
    }
}
