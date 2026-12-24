#![forbid(unsafe_code)]

//! `air`: the count of a capture by hand.

use std::{path::PathBuf, process::ExitCode};

use clap::Parser;
use oer_hil_host_air::{Station, judge};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};

/// Count what a monitor capture heard of each station, and what of it was acknowledged and not
/// heard. The ends of a capture are not judged here: a frame at one of them may be one of many.
#[derive(Parser)]
struct Arguments {
    /// The pcap file, with radiotap headers.
    file: PathBuf,
    /// A transmitter that gets a row of its own; repeated.
    #[arg(long = "station", value_name = "NAME=MAC", value_parser = station)]
    stations: Vec<Station>,
}

fn station(text: &str) -> Result<Station, String> {
    let (name, address) = text.split_once('=').ok_or("not NAME=MAC")?;
    let octets = address
        .split(':')
        .map(|octet| u8::from_str_radix(octet, 16))
        .collect::<Result<Vec<_>, _>>()
        .ok()
        .and_then(|octets| <[u8; Eui48::LEN]>::try_from(octets).ok())
        .ok_or("the address is not six octets with colons")?;
    Ok(Station {
        name: name.to_owned(),
        address: IndividualAddress::new(Eui48::new(octets))
            .ok_or("the address is no individual one")?,
    })
}

fn main() -> ExitCode {
    let Arguments { file, stations } = Arguments::parse();
    let counted = std::fs::read(&file)
        .map_err(|error| error.to_string())
        .and_then(|octets| judge(&octets, &stations).map_err(|error| error.to_string()));
    match counted {
        Ok(table) => {
            println!("{table}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("air: {}: {error}", file.display());
            ExitCode::from(2)
        }
    }
}
