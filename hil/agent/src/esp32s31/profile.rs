//! The chip's sampler as the profile service's
//! (`oer-hil-services-profile`, `profile/sampler`).

use core::task::{Context, Poll};

use oer_hil_services_profile::sampler::{Account, End, MOST, Sampler as Service, Served, Tick};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::sampler::{
    self as chip, BATCH, Idle, Opened, Period, Runs, Signal, Timer,
};

/// The chip's sampler, with room for `N` ticks.
pub struct Sampler<const N: usize> {
    sampler: chip::Sampler<'static, Timer, N>,
    signal: &'static Signal,
}

const _: () = {
    if BATCH != MOST {
        panic!("the handler wakes the console for a whole event");
    }
};

/// What [`served`] gives: the image's sampler as its service.
pub type Serving<const N: usize> = Served<Sampler<N>>;

/// The service over a sampler the image opened (`sampler::Storage::init`): an
/// observing value of the image's console.
pub fn served<const N: usize>((sampler, idle, signal): Opened<N>) -> Served<Sampler<N>> {
    Served::new(Sampler { sampler, signal }, idle)
}

impl<const N: usize> Service for Sampler<N> {
    type Idle = Idle<Timer>;
    type Runs = Runs;

    fn start(&mut self, idle: Self::Idle, period: Duration) -> Result<Runs, Self::Idle> {
        match Period::new(period) {
            Ok(period) => self.sampler.start(idle, period),
            Err(_) => Err(idle),
        }
    }

    fn stop(&mut self, runs: Runs) -> Runs {
        self.sampler.stop(runs)
    }

    fn ended(&mut self, runs: Runs) -> Result<(Account, Self::Idle), Runs> {
        self.sampler.ended(runs).map(|(account, idle)| {
            (
                Account {
                    ticks: account.ticks,
                    missed: account.missed,
                    end: match account.end {
                        chip::End::Stopped => End::Stopped,
                        chip::End::RanOut => End::RanOut,
                    },
                },
                idle,
            )
        })
    }

    fn waits(&self) -> usize {
        self.sampler.waits()
    }

    fn poll_ticks(&mut self, _: &Runs, cx: &mut Context<'_>) -> Poll<()> {
        while !self.sampler.is_due() {
            // One that is refused is polled by another executor than the handler's: nothing
            // would wake it.
            match self.signal.poll_take(cx) {
                Poll::Ready(Ok(_)) => {}
                Poll::Ready(Err(_)) | Poll::Pending => return Poll::Pending,
            }
        }
        Poll::Ready(())
    }

    fn tick(&self) -> Option<Tick> {
        self.sampler.sample().map(|sample| Tick {
            pc: sample.pc(),
            caller: sample.caller(),
            level: sample.level().byte(),
            beside: sample.beside(),
        })
    }
}
