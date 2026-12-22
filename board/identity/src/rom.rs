//! What a board's ROM prints when it resets.

/// The ROM's last `rst:… boot:…` line in `console`.
pub fn reset_line(console: &str) -> Option<String> {
    console
        .lines()
        .map(str::trim)
        .rfind(|line| is_reset_line(line))
        .map(str::to_owned)
}

/// Whether `line` is a ROM reset line: a ROM that answers, booting from
/// flash or waiting for a download.
pub fn is_reset_line(line: &str) -> bool {
    line.starts_with("rst:") && line.contains("boot:")
}

#[cfg(test)]
mod tests;
