//! Many clients of one network on one radio: an interface for each, with an address of its own on the air, and one program for all.
//!
//! One machine with many links into one network answers for the address of each by every link, and sends from any by the first. So
//! each interface here answers ARP for its own address alone and asks by it, and what goes from a client's address, or is marked as
//! its, goes by a table of its own.

use core::net::Ipv4Addr;
use std::collections::BTreeMap;
use std::time::Instant;

use oer_lab_capture::Machine;
use oer_lab_records::station::{
    StationAddress, StationJoined, StationLeft, StationTells, address_of_many,
};

use super::{Client, Look, POLL, Place, Program, lease, look, network, refusals};
use crate::Result;

/// The most of them: as many as an access point of ours has places for.
pub const MOST: u8 = 15;
/// How long all may take to join, one behind the other.
const JOINS: std::time::Duration = std::time::Duration::from_secs(120);
/// The table and the mark of the first, and the place of its rules. Those of the others follow. The router's `ip`, BusyBox's, takes no
/// table above 1 023.
const TABLE: u32 = 500;
const RULE: u32 = 1_100;

/// Where they are on their machine. Of `place` the interface's name is the front of theirs.
pub struct Crowd {
    pub place: Place,
}

/// What a crowd does for the whole of its membership, and asks meanwhile.
pub trait Members {
    /// All have joined and have their addresses. An error ends it.
    ///
    /// # Errors
    /// What stands on the membership could not be set up, or its asker is gone.
    fn joined(&mut self, joined: &[StationJoined]) -> Result<()>;
    fn cancelled(&self) -> bool;
}

/// The mark of what goes by client `number`'s link.
pub const fn mark(number: u8) -> u32 {
    TABLE.saturating_add(number as u32)
}

impl Crowd {
    /// The interface of client `number`.
    pub fn interface(&self, number: u8) -> String {
        format!("{}{number}", self.place.interface)
    }

    fn start_script(&self, client: &Client, size: u8) -> String {
        let Place { phy, directory, .. } = &self.place;
        let file = client.configuration();
        let mut script = format!(
            "set -e\n{phy}\numask 077\nrm -rf {directory}\nmkdir {directory}\n\
             cat > {directory}/client.conf <<'OER_CLIENT'\n{file}OER_CLIENT\n\
             cat > {directory}/lease <<'OER_LEASE'\n#!/bin/sh\n\
             test \"$1\" != bound || echo \"bound $ip/$mask $serverid\"\nOER_LEASE\nchmod 700 {directory}/lease\n"
        );
        let mut program = "exec wpa_supplicant".to_owned();
        for number in 0..size {
            let interface = self.interface(number);
            // A radio gives every interface its one address.
            let address = address_of_many(number)
                .map(|octet| format!("{octet:02x}"))
                .join(":");
            script.push_str(&format!(
                "iw phy \"$phy\" interface add {interface} type managed addr {address}\n\
                 echo 1 > /proc/sys/net/ipv6/conf/{interface}/disable_ipv6\n\
                 echo 1 > /proc/sys/net/ipv4/conf/{interface}/arp_ignore\n\
                 echo 2 > /proc/sys/net/ipv4/conf/{interface}/arp_announce\n\
                 ip link set {interface} up\niw dev {interface} set power_save off\n"
            ));
            if number > 0 {
                program.push_str(" -N");
            }
            program.push_str(&format!(" -i {interface} -c {directory}/client.conf"));
        }
        script + &format!("echo $$ > {directory}/pid\n{program}\n")
    }

    /// Print how many interfaces are up.
    fn up_script(&self, size: u8) -> String {
        let states = (0..size)
            .map(|number| format!(" /sys/class/net/{}/operstate", self.interface(number)))
            .collect::<String>();
        format!("cat{states} 2>/dev/null | grep -cx up || true\n")
    }

    /// Ask for a lease by each, all at once, and print them in their order.
    fn lease_script(&self, size: u8) -> String {
        let Place {
            directory, dhcp, ..
        } = &self.place;
        let asks = (0..size)
            .map(|number| {
                format!(
                    "{dhcp} -f -q -n -t 4 -T 3 -i {} -s {directory}/lease > {directory}/leased.{number} 2>/dev/null &\n",
                    self.interface(number)
                )
            })
            .collect::<String>();
        let says = (0..size)
            .map(|number| format!("grep '^bound ' {directory}/leased.{number} || echo none\n"))
            .collect::<String>();
        format!("{asks}wait\n{says}")
    }

    fn address_script(&self, number: u8, address: Ipv4Addr, prefix: u8, by: Ipv4Addr) -> String {
        let interface = self.interface(number);
        let (table, rule) = (mark(number), RULE.saturating_add(number.into()));
        format!(
            "ip address add {address}/{prefix} dev {interface} noprefixroute\n\
             ip route add {}/{prefix} dev {interface} src {address} table {table}\n\
             ip rule add from {address} table {table} pref {rule}\n\
             ip rule add fwmark {table} table {table} pref {rule}\n\
             case \"$(ip -4 route get {by} from {address}) \" in *\" dev {interface} \"*) ;; *) \
             echo 'another link of this machine leads to the access point' >&2; exit 6;; esac\n",
            network(address, prefix)
        )
    }

    /// Client `number` goes, and the others stay: its interface goes down, and its driver tells the access point.
    pub fn one_leaves_script(&self, number: u8) -> String {
        format!("ip link set {} down\n", self.interface(number))
    }

    /// Take away whatever a crowd left here, one that was cut among them. Where there is nothing it does nothing.
    pub fn leave_script(&self) -> String {
        let others = (0..MOST)
            .map(|number| {
                let (interface, table) = (self.interface(number), mark(number));
                format!(
                    "test ! -e /sys/class/net/{interface} || iw dev {interface} del || exit 1\n\
                     while ip rule del table {table} 2>/dev/null; do :; done\n"
                )
            })
            .collect::<String>();
        // The program and its directory are a client's, whose own interface is none of these.
        others_behind_the_program(&self.place.leave_script(), &others)
    }
}

/// `others` goes behind the program's end, and before the files, by whose presence a cut crowd is known, go.
fn others_behind_the_program(leave: &str, others: &str) -> String {
    match leave.split_once("if test -e ") {
        Some((program, files)) => format!("{program}{others}if test -e {files}"),
        None => format!("{leave}{others}"),
    }
}

/// Join by `size` times `client` at `crowd` of `machine`, whose radio is free, until `members` is cancelled, and leave: how each
/// did, in their order.
///
/// # Errors
/// One of them did not join, had no address, or was ended by its program; or something of it is left.
pub fn join<M: Machine>(
    machine: &mut M,
    crowd: &Crowd,
    (client, size): (&Client, u8),
    members: &mut impl Members,
) -> Result<Vec<StationLeft>> {
    if !(1..=MOST).contains(&size)
        || client.address != StationAddress::Dhcp
        || client.tells != StationTells::Events
    {
        return Err(format!(
            "a crowd is of 1 to {MOST} clients, each asks for its address and tells no key"
        ));
    }
    let mut program = Program::start(machine, &crowd.start_script(client, size))?;
    let stayed = stays(machine, crowd, size, &mut program, members);
    let left = machine.run(&crowd.leave_script());
    let ended = program.end();
    let told = match (&stayed, left, ended) {
        (_, Ok(_), Ok(told)) => told,
        (stayed, left, ended) => {
            let whys = [
                stayed.as_ref().err().cloned(),
                left.err()
                    .map(|why| format!("the clients were not taken away: {why}")),
                ended.err(),
            ];
            return Err(whys.into_iter().flatten().collect::<Vec<_>>().join("; "));
        }
    };
    match stayed {
        Ok(counts) => Ok((0..size)
            .zip(counts)
            .map(|(number, (sent, received))| StationLeft {
                joins: told
                    .joins
                    .get(&crowd.interface(number))
                    .copied()
                    .unwrap_or(0),
                sent,
                received,
                // Their one program does not say whose a key is.
                igtk: None,
            })
            .collect()),
        Err(why) => match refusals(&told.said) {
            told if told.is_empty() => Err(why),
            told => Err(format!("{why}; the clients told of {}", told.join(", "))),
        },
    }
}

fn stays<M: Machine>(
    machine: &mut M,
    crowd: &Crowd,
    size: u8,
    program: &mut Program,
    members: &mut impl Members,
) -> Result<Vec<(u64, u64)>> {
    let gone = || Err("the clients' program ended by itself".to_owned());
    let began = Instant::now();
    loop {
        let up = machine.run(&crowd.up_script(size))?;
        if up.trim() == size.to_string() {
            break;
        }
        if program.ended()? {
            return gone();
        }
        if members.cancelled() {
            return Err("it was stopped before all had joined".to_owned());
        }
        if began.elapsed() > JOINS {
            return Err(format!(
                "{} of {size} joined in {} s",
                up.trim(),
                JOINS.as_secs()
            ));
        }
        std::thread::sleep(POLL);
    }
    let leases = machine
        .run(&crowd.lease_script(size))
        .map_err(|why| format!("their leases: {why}"))?;
    let leases = (0..size)
        .zip(leases.lines())
        .map(|(number, text)| lease(text).map_err(|why| format!("client {number}: {why}")))
        .collect::<Result<Vec<_>>>()?;
    let mut first = Vec::new();
    let mut joined = Vec::new();
    for (number, (address, prefix, access_point)) in (0..size).zip(leases) {
        let script = crowd.address_script(number, address, prefix, access_point);
        drop(
            machine
                .run(&format!("set -e\n{script}"))
                .map_err(|why| format!("client {number}'s way to the access point: {why}"))?,
        );
        let Look {
            width,
            sent,
            received,
            management_protected,
        } = looks(machine, crowd, number).map_err(|why| format!("client {number}: {why}"))?;
        first.push((sent, received));
        joined.push(StationJoined {
            address,
            access_point,
            width,
            management_protected,
        });
    }
    if joined.len() != usize::from(size) {
        return Err(format!("{} of {size} had an address", joined.len()));
    }
    members.joined(&joined)?;
    while !members.cancelled() {
        if program.ended()? {
            return gone();
        }
        std::thread::sleep(POLL);
    }
    (0..size)
        .zip(first)
        .map(|(number, (sent, received))| {
            let now = counts(machine, crowd, number)?;
            now.0
                .checked_sub(sent)
                .zip(now.1.checked_sub(received))
                .ok_or_else(|| "the counts of the radio's interface are unreadable".to_owned())
        })
        .collect()
}

fn looks<M: Machine>(machine: &mut M, crowd: &Crowd, number: u8) -> Result<Look> {
    let place = Place {
        interface: crowd.interface(number),
        phy: String::new(),
        directory: String::new(),
        dhcp: String::new(),
        routing: super::Routing::Apart,
    };
    look(&machine.run(&place.look_script())?)
}

/// The packets that it sent and received.
fn counts<M: Machine>(machine: &mut M, crowd: &Crowd, number: u8) -> Result<(u64, u64)> {
    let text = machine.run(&format!(
        "cat /sys/class/net/{0}/statistics/tx_packets /sys/class/net/{0}/statistics/rx_packets\n",
        crowd.interface(number)
    ))?;
    let mut counts = text.lines().map(|line| line.trim().parse::<u64>().ok());
    counts
        .next()
        .flatten()
        .zip(counts.next().flatten())
        .ok_or_else(|| "the counts of the radio's interface are unreadable".to_owned())
}

/// The joins of each interface among the lines that one program tells of all.
pub(super) fn joined_by(joins: &mut BTreeMap<String, u32>, line: &str) {
    if line.contains("CTRL-EVENT-CONNECTED") {
        let interface = line.split_once(": ").map_or("", |(front, _)| front);
        let count = joins.entry(interface.to_owned()).or_default();
        *count = count.saturating_add(1);
    }
}

#[cfg(test)]
mod tests;
