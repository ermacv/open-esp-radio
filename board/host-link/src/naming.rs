//! The lines of a device in their order, each with the image that said it. A line whose image is
//! not known yet waits for the frame that tells: the next `Stage` or `Hello`. So the loss of a
//! `Stage` costs that frame and no line.

use oer_protocols_host_link_wire::{Hello, Image, LaneSaid, Speaker, Stage, Turn};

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

    /// Before the program's first `Stage` the bootstrap alone spoke. Before the bootstrap's first
    /// nobody did. One that comes again tells of its own image alone.
    fn stage(&mut self, stage: Stage) {
        let whose = match stage {
            Stage::Bootstrap {
                turn: Turn::First, ..
            } => return,
            Stage::Bootstrap {
                turn: Turn::Again, ..
            }
            | Stage::Program {
                turn: Turn::Again, ..
            } => return self.since_the_gap(stage.image(), &[]),
            Stage::Program {
                turn: Turn::First,
                bootstrap: Some(table),
                ..
            } => Whose::Image(Image {
                speaker: Speaker::Bootstrap,
                table,
            }),
            Stage::Program {
                turn: Turn::First,
                bootstrap: None,
                ..
            } => Whose::Unnamed(Speaker::Bootstrap),
        };
        for heard in self.waiting.iter_mut().filter(|heard| heard.waits()) {
            heard.whose = whose;
        }
    }

    fn hello(&mut self, hello: &Hello) {
        let lanes: Vec<LaneSaid> = hello.lanes.iter().collect();
        let image = Image {
            speaker: Speaker::Program,
            table: hello.table,
        };
        self.since_the_gap(image, &lanes);
    }

    /// The image that spoke before it said this has its first `Stage` in the last gap or before
    /// it, so what came since is its own. Of the lines before that gap those of a lane are the
    /// program's, since the bootstrap has none; of another nobody can say whose it is.
    fn since_the_gap(&mut self, image: Image, lanes: &[LaneSaid]) {
        let mut since = true;
        for heard in self.waiting.iter_mut().rev() {
            if heard.is_a_gap() {
                since = false;
            }
            let of_a_lane = image.speaker == Speaker::Program && heard.is_of_a_lane();
            if heard.waits() && (since || of_a_lane) {
                heard.whose = Whose::Image(image);
                heard.name_lane(lanes);
            }
        }
    }
}

#[cfg(test)]
mod tests;
