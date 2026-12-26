//! A kept console shown again without a board, as it was while it came.

use oer_board_host_link::{Heard, Held};
use oer_build_image_build::Result;

use crate::monitor::Monitor;

/// Show the console kept in `path` by the tables `held`.
///
/// # Errors
///
/// Something of it is lost or damaged, which is told after all of it is shown; or the file does
/// not read.
pub(crate) fn file(path: &std::path::Path, held: &Held<'_, '_>) -> Result<()> {
    let mut from = std::fs::File::open(path)?;
    show(&mut from, held, &mut std::io::stdout().lock())
}

fn show(
    from: &mut impl std::io::Read,
    held: &Held<'_, '_>,
    to: &mut impl std::io::Write,
) -> Result<()> {
    let mut reader = Monitor::new(None);
    let mut place = [0; 4096];
    let mut flaws = 0_usize;
    let mut tell = |lines: Vec<Heard>| -> Result<()> {
        for heard in lines {
            flaws = flaws.saturating_add(usize::from(heard.is_a_flaw()));
            writeln!(to, "{}", heard.show(held))?;
        }
        Ok(())
    };
    loop {
        let length = from.read(&mut place)?;
        if length == 0 {
            tell(reader.end())?;
            break;
        }
        // What is asked of a board has nobody to answer here.
        tell(reader.take(place.get(..length).unwrap_or_default()).lines)?;
    }
    if flaws > 0 {
        return Err(format!("the console has {flaws} losses or damaged pieces").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
