//! What the application does: the sources of its lines, and the loop that writes them.
//! It names no chip: the console, the time and the reset's cause come from the start.

use core::fmt::{self, Debug, Write as _};

use embedded_io_async::Write;
use oer::time::{Duration, Instant, Timer};

use crate::line::Line;

/// One source of a line, read through a trait object.
trait Source<C> {
    fn read(&self) -> Reading<C>;
}

#[derive(Debug, PartialEq)]
enum Reading<C> {
    Running { seconds: u64 },
    LastReset { cause: C },
}

/// How long the application runs.
struct Uptime<'a, T> {
    timer: &'a T,
    since: Instant,
}

impl<C, T: Timer> Source<C> for Uptime<'_, T> {
    fn read(&self) -> Reading<C> {
        let ran = self.timer.now().checked_duration_since(self.since);
        Reading::Running {
            seconds: ran.map_or(0, |ran| ran.as_micros() / 1_000_000),
        }
    }
}

/// Why the chip started.
struct LastReset<C>(C);

impl<C: Copy> Source<C> for LastReset<C> {
    fn read(&self) -> Reading<C> {
        Reading::LastReset { cause: self.0 }
    }
}

/// What stands for a reading that is longer than a line.
const TOO_LONG: &[u8] = b"a reading longer than a line\r\n";

/// Once a second write a line of each source that changed. A console that refuses a
/// line loses that line. `well` is called once, when the first line is out: then the
/// application does what it is for.
pub(crate) async fn run<C: Copy + Debug + PartialEq>(
    console: &mut impl Write,
    timer: impl Timer,
    reset: C,
    well: impl FnOnce(),
) -> ! {
    let uptime = Uptime {
        timer: &timer,
        since: timer.now(),
    };
    let reset = LastReset(reset);
    let sources: [&dyn Source<C>; 2] = [&uptime, &reset];
    let mut written = [const { None }; 2];
    let mut well = Some(well);
    loop {
        for (source, written) in sources.into_iter().zip(&mut written) {
            let reading = Some(source.read());
            if reading == *written {
                continue;
            }
            let mut line = Line::new();
            #[expect(
                clippy::use_debug,
                reason = "the application's own task, whose stack's size is declared, formats its text"
            )]
            let bytes = match writeln!(line, "{reading:?}") {
                Ok(()) => line.bytes(),
                Err(fmt::Error) => TOO_LONG,
            };
            if console.write_all(bytes).await.is_ok() {
                *written = reading;
                if let Some(well) = well.take() {
                    well();
                }
            }
        }
        if let Some(next) = timer.now().checked_add(Duration::from_secs(1)) {
            timer.wait_until(next).await;
        }
    }
}
