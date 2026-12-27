//! The chip's sampler as the profile service's
//! (`oer-hil-services-profile`, `profile/sampler`).

use core::task::{Context, Poll};

use oer_hil_services_profile::sampler::{
    Account, End, MOST, Sampler as Service, Served, Started, Stopping, Tick,
};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::sampler::{
    self as chip, BATCH, Opened, OwnLine, Period, Signal, Stands,
};
use oer_soc_espressif_family_interrupt_table::{Entry, LineByte};

/// The chip's sampler, whose handler is entry `I`'s, with room for `N` ticks.
pub struct Sampler<'l, I: Entry<Byte: LineByte<0>>, const N: usize> {
    sampler: chip::Sampler<'static, OwnLine<'l, I>, N>,
    signal: &'static Signal,
}

const _: () = {
    if BATCH != MOST {
        panic!("the handler wakes the console for a whole event");
    }
};

/// What [`served`] gives: the image's sampler as its service.
pub type Serving<'l, I, const N: usize> = Served<Sampler<'l, I, N>>;

/// The service over a sampler the image opened (`sampler::Rest::on`): an
/// observing value of the image's console.
pub fn served<I: Entry<Byte: LineByte<0>>, const N: usize>(
    (sampler, signal): Opened<'_, I, N>,
) -> Serving<'_, I, N> {
    Served::new(Sampler { sampler, signal })
}

impl<I: Entry<Byte: LineByte<0>>, const N: usize> Service for Sampler<'_, I, N> {
    fn start(&mut self, period: Duration) -> Started {
        let Ok(period) = Period::new(period) else {
            return Started::PeriodRefused;
        };
        match self.sampler.stands() {
            Stands::Idle(idle) => {
                idle.start(period);
                Started::Started
            }
            // The service asks for the end of a session before it starts another.
            Stands::Runs(_) | Stands::Ended(_) => Started::Runs,
        }
    }

    fn stop(&mut self) -> Stopping {
        match self.sampler.stands() {
            Stands::Runs(runs) => {
                runs.stop();
                Stopping::Asked
            }
            Stands::Idle(_) | Stands::Ended(_) => Stopping::NoSession,
        }
    }

    fn ended(&mut self) -> Option<Account> {
        match self.sampler.stands() {
            Stands::Ended(account) => Some(Account {
                ticks: account.ticks,
                missed: account.missed,
                end: match account.end {
                    chip::End::Stopped => End::Stopped,
                    chip::End::RanOut => End::RanOut,
                },
            }),
            Stands::Idle(_) | Stands::Runs(_) => None,
        }
    }

    fn waits(&self) -> usize {
        self.sampler.waits()
    }

    fn poll_ticks(&mut self, cx: &mut Context<'_>) -> Poll<()> {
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
