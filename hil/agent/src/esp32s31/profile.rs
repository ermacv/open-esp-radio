//! The chip's sampler as the profile service's
//! (`oer-hil-services-profile`, `profile/sampler`).

use oer_hil_services_profile::sampler::{Account, End, Sampler as Service, Served, Tick};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::sampler::{
    self as chip, Idle, Opened, Period, Runs, SamplerTimer, Timer,
};
use oer_soc_espressif_family_interrupt_table::Entry;

/// The chip's sampler on the timer `T`, bound to the table's entry `I`, with
/// room for `N` ticks.
pub struct Sampler<I, T, const N: usize>(chip::Sampler<'static, Timer<I, T>, N>)
where
    I: Entry<Part = T::Interrupt> + 'static,
    T: SamplerTimer;

/// What [`served`] gives: the image's sampler as its service.
pub type Serving<I, T, const N: usize> = Served<Sampler<I, T, N>>;

/// The service over a sampler the image opened (`sampler::Storage::init`): an
/// observing value of the image's console.
pub fn served<I, T, const N: usize>((sampler, idle): Opened<I, T, N>) -> Served<Sampler<I, T, N>>
where
    I: Entry<Part = T::Interrupt> + 'static,
    T: SamplerTimer,
{
    Served::new(Sampler(sampler), idle)
}

impl<I, T, const N: usize> Service for Sampler<I, T, N>
where
    I: Entry<Part = T::Interrupt> + 'static,
    T: SamplerTimer,
{
    type Idle = Idle<Timer<I, T>>;
    type Runs = Runs;

    fn start(&mut self, idle: Self::Idle, period_micros: u32) -> Result<Runs, Self::Idle> {
        match Period::new(Duration::from_micros(u64::from(period_micros))) {
            Ok(period) => self.0.start(idle, period),
            Err(_) => Err(idle),
        }
    }

    fn stop(&mut self, runs: Runs) -> Runs {
        self.0.stop(runs)
    }

    fn ended(&mut self, runs: Runs) -> Result<(Account, Self::Idle), Runs> {
        self.0.ended(runs).map(|(account, idle)| {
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

    fn tick(&mut self) -> Option<Tick> {
        self.0.sample().map(|sample| Tick {
            pc: sample.pc(),
            caller: sample.caller(),
            level: sample.level(),
        })
    }
}
