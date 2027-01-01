//! What the application of a scenario is told and what it says, by numbers: the program of the interpreter and the counter include
//! this file, so each has one meaning. The application asks for one thing after the other ([`told`](crate::says::told)): the thing
//! as its part 0, and its numbers as the parts behind.

/// It is over.
pub(crate) const OVER: u32 = 0;
/// A mark of the count, by its number.
pub(crate) const MARKS: u32 = 1;
/// The MAC has interrupted for what landed: then the hart rests, or the level alone runs.
pub(crate) const INTERRUPTED: u32 = 2;
pub(crate) const RESTS: u32 = 0;
pub(crate) const LEVEL_ALONE: u32 = 1;
/// The program gives datagrams at once: how many, of how many octets, to which station the first, and by turns among how many.
pub(crate) const GIVES: u32 = 3;
/// The program reads all that came, and says how many they were ([`HEARD`]).
pub(crate) const READS: u32 = 4;
/// The air takes what is published, and ends it, until nothing more comes of it.
pub(crate) const AIR: u32 = 5;
/// The level is woken for nothing.
pub(crate) const NOTHING: u32 = 6;
/// So many microseconds pass, and the network runs if what it waited for is come.
pub(crate) const LATER: u32 = 7;
/// The hart rests.
pub(crate) const REST: u32 = 8;

/// What is asked before the first thing: the stations that are linked, and whether the program gives anything.
pub(crate) const LINKED: u32 = 1;
pub(crate) const DOES_GIVE: u32 = 2;

/// What the program says: the places for stations of the image,
pub(crate) const PLACES: u32 = 0;
/// the units that one interrupt tells of,
pub(crate) const TOLD_AT_ONCE: u32 = 1;
/// our address of the radio, in two parts, and that of the first station,
pub(crate) const OWN: [u32; 2] = [2, 3];
pub(crate) const STATION: [u32; 2] = [4, 5];
/// our address of the network, and that of the first station,
pub(crate) const OWN_IP: u32 = 6;
pub(crate) const STATION_IP: u32 = 7;
/// the port that its socket has,
pub(crate) const PORT: u32 = 8;
/// and how many datagrams it read.
pub(crate) const HEARD: u32 = 9;
