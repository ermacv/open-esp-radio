#![no_std]
#![forbid(unsafe_code)]

//! What the application of a scenario is told and what it says, by numbers that the program in the interpreter and the counter
//! agree on. The application asks for one thing after the other by the function `told` of its program: the thing as its part 0,
//! and its numbers as the parts behind. By the function `fact` it says something of itself.

/// It is over.
pub const OVER: u32 = 0;
/// A mark of the count, by its number.
pub const MARKS: u32 = 1;
/// The MAC has interrupted for what landed: then the hart rests, or the level alone runs.
pub const INTERRUPTED: u32 = 2;
pub const RESTS: u32 = 0;
pub const LEVEL_ALONE: u32 = 1;
/// The program gives datagrams at once: how many, of how many octets, to which station the first, and by turns among how many.
/// [`EVERYONE`] is no station, and all of them.
pub const GIVES: u32 = 3;
pub const EVERYONE: u32 = 0xff;
/// The program reads all that came, and says how many datagrams they were ([`HEARD`]) and how many octets of its stream
/// ([`STREAMED`]).
pub const READS: u32 = 4;
/// The air takes what is published, and ends it, until nothing more comes of it.
pub const AIR: u32 = 5;
/// The level is woken for nothing.
pub const NOTHING: u32 = 6;
/// So many microseconds pass, and the network runs if what it waited for is come.
pub const LATER: u32 = 7;
/// The hart rests.
pub const REST: u32 = 8;

/// The program takes the connection that the other side opened.
pub const ACCEPTS: u32 = 9;
/// The program writes texts to its stream at once: how many, and of how many octets.
pub const WRITES: u32 = 10;
/// The program says no more to its stream.
pub const ENDS: u32 = 11;
/// Its stream is over, and it lets it go.
pub const LETS_GO: u32 = 12;
/// Frames land as the network takes the next one from its port, whenever that is. The program asks for them then by the part
/// [`LANDS_MEANWHILE`], until the answer is nought: each time the MAC has interrupted for some.
pub const MEANWHILE: u32 = 13;
pub const LANDS_MEANWHILE: u32 = 15;

/// What is asked before the first thing: the stations that are linked, whether the program gives anything, whether the
/// network of a station has its address by a lease, and of how many beacons of an access point one is a DTIM's: nought sends none;
/// what its controller asked for of each client ([`WATCHED`], [`TIMED`]); the clients of the silent access point beside a station;
/// and, of a radio of both roles, whether the access point's plays.
pub const LINKED: u32 = 1;
pub const DOES_GIVE: u32 = 2;
pub const IS_LEASED: u32 = 3;
pub const BEACONS: u32 = 4;
pub const ASKED_FOR: u32 = 5;
/// It watches the TIDs of each.
pub const WATCHED: u32 = 1;
/// And it gave each agreement a time for which it may be idle.
pub const TIMED: u32 = 2;
pub const BESIDE: u32 = 6;
pub const IS_THE_ACCESS_POINT: u32 = 7;

/// What the program says: the places for stations of the image,
pub const PLACES: u32 = 0;
/// the units that one interrupt tells of,
pub const TOLD_AT_ONCE: u32 = 1;
/// our address of the radio, in two parts, and that of the first station,
pub const OWN: [u32; 2] = [2, 3];
pub const STATION: [u32; 2] = [4, 5];
/// our address of the network, and that of the first station,
pub const OWN_IP: u32 = 6;
pub const STATION_IP: u32 = 7;
/// the port that its socket has,
pub const PORT: u32 = 8;
/// and how many datagrams it read, and octets of its stream.
pub const HEARD: u32 = 9;
pub const STREAMED: u32 = 10;
/// Before that it says what its image has room for: the datagrams that lie unread in its socket, and the whole segments of its
/// stream that are under way at once, from it and to it.
pub const UNREAD: u32 = 11;
pub const WRITTEN: u32 = 12;
pub const WINDOW: u32 = 13;
