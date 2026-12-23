// The application: the console's stream and the sources of its lines.

use core::convert::Infallible;
use core::fmt::{self, Write as _};

use embedded_io_async::Write as _;
use oer::time::{Duration, Instant, Timer};
use oer::{Boot, Console, Error, Peripherals, ResetCause, Started, UsbConsole};

use line::Line;

oer::entry!(boot);

/// One source of a line, read through a trait object.
trait Source {
    fn read(&self) -> Reading;
}

#[derive(Debug, PartialEq)]
enum Reading {
    Running { seconds: u64 },
    LastReset { cause: ResetCause },
}

/// How long the application runs.
struct Uptime;

impl Source for Uptime {
    fn read(&self) -> Reading {
        Reading::Running {
            seconds: Instant::now().as_secs(),
        }
    }
}

/// Why the chip started.
struct LastReset(ResetCause);

impl Source for LastReset {
    fn read(&self) -> Reading {
        Reading::LastReset { cause: self.0 }
    }
}

fn boot(p: Peripherals, mut boot: Boot) -> Result<impl Started, Error> {
    let console = Console::open(p.console, &mut boot)?;
    let reset = LastReset(boot.evidence().reset_cause);
    Ok(boot.run(move || report(console, reset)))
}

/// A line of `reading`.
fn line(reading: &Option<Reading>) -> Result<Line, fmt::Error> {
    let mut line = Line::new();
    writeln!(line, "{reading:?}")?;
    Ok(line)
}

async fn report(mut console: UsbConsole, reset: LastReset) -> Result<Infallible, Error> {
    let sources: [&dyn Source; 2] = [&Uptime, &reset];
    let mut written = [const { None }; 2];
    loop {
        for (source, written) in sources.into_iter().zip(&mut written) {
            let reading = Some(source.read());
            if reading == *written {
                continue;
            }
            #[expect(
                clippy::unwrap_used,
                reason = "an application's own panic: what this example shows its declared stack allows"
            )]
            let line = line(&reading).unwrap();
            console
                .write_all(line.bytes())
                .await
                .map_err(|_| Error::Console)?;
            *written = reading;
        }
        Timer::after(Duration::from_secs(1)).await;
    }
}
