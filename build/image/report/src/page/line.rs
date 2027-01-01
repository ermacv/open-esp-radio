//! A small line of values by their time, as an inline drawing.

use super::escape;

/// One value of a line.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Value {
    /// Where it stands from left to right, in any unit.
    pub at: u64,
    pub value: u64,
    /// What shows over it.
    pub title: String,
    /// The class of its mark: `bad`, `good` or none.
    pub class: &'static str,
    /// Whether the line begins anew here: what is before does not compare.
    pub anew: bool,
}

const WIDTH: u64 = 400;
const HEIGHT: u64 = 44;
/// A mark's half width, which the ends of the line keep free.
const EDGE: u64 = 4;

/// The line of `values`, which are in the order of their places, over the places `from` to `to`. Its height goes from the least
/// value to the most, and no less than a twentieth of the most, so that a still line looks still.
pub fn line(values: &[Value], (from, to): (u64, u64)) -> String {
    let most = values.iter().map(|of| of.value).max().unwrap_or(0);
    let least = values.iter().map(|of| of.value).min().unwrap_or(0);
    let high = most.saturating_sub(least).max(most / 20).max(1);
    let wide = to.saturating_sub(from).max(1);
    let x = |at: u64| {
        let part = at.saturating_sub(from).min(wide);
        let along = part.saturating_mul(WIDTH - 2 * EDGE).checked_div(wide);
        along.unwrap_or(0).saturating_add(EDGE)
    };
    let y = |value: u64| {
        let part = most.saturating_sub(value);
        let down = part.saturating_mul(HEIGHT - 2 * EDGE).checked_div(high);
        down.unwrap_or(0).saturating_add(EDGE)
    };
    let mut out = format!("<svg viewBox=\"0 0 {WIDTH} {HEIGHT}\" class=\"line\" role=\"img\">");
    let mut points = String::new();
    let mut marks = String::new();
    for of in values {
        let (x, y) = (x(of.at), y(of.value));
        if of.anew {
            out.push_str(&format!("<polyline points=\"{points}\"/>"));
            points.clear();
            marks.push_str(&format!("<path class=\"anew\" d=\"M{x} 0V{HEIGHT}\"/>"));
        }
        points.push_str(&format!("{x},{y} "));
        marks.push_str(&format!(
            "<circle class=\"{}\" cx=\"{x}\" cy=\"{y}\" r=\"{}\"><title>{}</title></circle>",
            of.class,
            if of.class.is_empty() { 2 } else { 4 },
            escape(&of.title)
        ));
    }
    out.push_str(&format!("<polyline points=\"{points}\"/>{marks}</svg>"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The dearest stands at the top and the cheapest at the bottom, a value's words are over its mark, and a line that begins
    /// anew is not joined to what is before.
    #[test]
    fn a_line_goes_from_value_to_value_until_it_begins_anew() {
        let of = |at, value, class, anew| Value {
            at,
            value,
            title: format!("<{value}>"),
            class,
            anew,
        };
        let values = [
            of(10, 100, "", false),
            of(15, 200, "bad", false),
            of(20, 150, "", true),
        ];
        let drawn = line(&values, (10, 20));
        for part in [
            "<polyline points=\"4,40 200,4 \"/>",
            "<polyline points=\"396,22 \"/>",
            "<path class=\"anew\" d=\"M396 0V44\"/>",
            "<circle class=\"bad\" cx=\"200\" cy=\"4\" r=\"4\"><title>&lt;200&gt;</title></circle>",
        ] {
            assert!(drawn.contains(part), "{part}\n{drawn}");
        }
        // One that stands still is flat, and does not fill the height.
        let still = [of(0, 1_000, "", false), of(1, 999, "", false)];
        assert!(line(&still, (0, 1)).contains("points=\"4,4 396,4 \""));
    }
}
