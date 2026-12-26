//! The lines of a device in their order, each with the image that said it. A line whose image is
//! not known yet waits for the frame that tells: the next `Stage` or `Hello`. So the loss of a
//! `Stage` costs that frame and no line.

use oer_protocols_host_link_wire::{Hello, Image, LaneSaid, Speaker, Stage};

use crate::console::Noted;
use crate::log::{Heard, What, Whose};

/// The lines that wait at the most. A program that never says who it is may say no less than one
/// that does: then they are shown as numbers.
pub const MAX_WAITING: usize = 64;

/// Gives each line its image.
#[derive(Debug, Default)]
pub struct Naming {
    /// From the first line whose image is not known, everything that came.
    waiting: Vec<Heard>,
}

impl Naming {
    /// Take what came next, and put behind `lines` what can be shown now.
    pub fn take(&mut self, noted: Noted, lines: &mut Vec<Heard>) {
        match noted {
            Noted::Began => self.settle(lines),
            Noted::Stage(stage) => {
                self.stage(stage);
                self.settle(lines);
            }
            Noted::Said(heard) => {
                if let What::Hello(hello) = &heard.what {
                    self.hello(hello);
                    self.settle(lines);
                }
                if self.waiting.is_empty() && !heard.waits() {
                    lines.push(heard);
                    return;
                }
                self.waiting.push(heard);
                if self.waiting.len() > MAX_WAITING {
                    self.settle(lines);
                }
            }
        }
    }

    /// Give what waits as it is: nothing came for a while, or nothing will.
    pub fn settle(&mut self, lines: &mut Vec<Heard>) {
        lines.append(&mut self.waiting);
    }

    /// Before a `Stage` of its start the bootstrap alone spoke: the program says its own first.
    fn stage(&mut self, stage: Stage) {
        let whose = match stage {
            Stage::Bootstrap { table }
            | Stage::Program {
                bootstrap: Some(table),
                ..
            } => Whose::Image(Image {
                speaker: Speaker::Bootstrap,
                table,
            }),
            Stage::Program {
                bootstrap: None, ..
            } => Whose::Unnamed(Speaker::Bootstrap),
        };
        for heard in self.waiting.iter_mut().filter(|heard| heard.waits()) {
            heard.whose = whose;
        }
    }

    /// The program's `Stage` was lost, so it lies in the last gap or before it, and what came
    /// since is the program's. Of the lines before that gap those of a lane are, since the
    /// bootstrap has none; of another nobody can say whose it is.
    fn hello(&mut self, hello: &Hello) {
        let lanes: Vec<LaneSaid> = hello.lanes.iter().collect();
        let whose = Whose::Image(Image {
            speaker: Speaker::Program,
            table: hello.table,
        });
        let mut since = true;
        for heard in self.waiting.iter_mut().rev() {
            if heard.is_a_gap() {
                since = false;
            }
            if heard.waits() && (since || heard.is_of_a_lane()) {
                heard.whose = whose;
                heard.name_lane(&lanes);
            }
        }
    }
}

#[cfg(test)]
mod tests;
