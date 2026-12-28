//! The mapped segments of an encoded image in their places.
//!
//! A mapped segment lies in the file at its offset in the window, for the loader maps whole pages. `espflash` fills
//! the way to it with the RAM's segments, each cut to what is left. Where the RAM ends 4 or 8 octets before that
//! place, no record fits between: a header alone has 8, and an empty one is none. `espflash` goes on for a whole page
//! then, and the segment is not where the bootstrap maps it. Two sizes of an image in some 16 000 meet that for each
//! size of its RAM.
//!
//! SOURCE: espflash 4.7.0 `src/image_format/idf.rs:606-646` (the fill), `:833-843` (`segment_padding`, whose last
//! case adds the page).

use sha2::{Digest as _, Sha256};

use crate::Result;

/// The octets of an image's header, its extended one among them, and of a segment's.
///
/// SOURCE: ESP-IDF 9a97f6c54ec638111ce55cd36581b3c192f15207, bootloader_support/include/esp_app_format.h.
const IMAGE_HEADER: usize = 24;
const HEADER: usize = 8;
/// What a sum of the segments' octets begins with (`ESP_ROM_CHECKSUM_INITIAL`, the same revision).
const CHECKSUM: u8 = 0xef;

/// One record of an image.
struct Record<'a> {
    address: u32,
    data: &'a [u8],
    /// Where its octets lie in the file.
    at: usize,
}

fn records(bytes: &[u8]) -> Result<Vec<Record<'_>>> {
    let count = *bytes.get(1).ok_or("truncated ESP image header")?;
    let mut rest = bytes
        .get(IMAGE_HEADER..)
        .ok_or("truncated ESP image header")?;
    let mut records = Vec::new();
    for _ in 0..count {
        let (address, behind) = rest.split_first_chunk().ok_or("truncated ESP segment")?;
        let (length, behind) = behind.split_first_chunk().ok_or("truncated ESP segment")?;
        let length = usize::try_from(u32::from_le_bytes(*length))?;
        let at = bytes.len().saturating_sub(behind.len());
        let (data, behind) = behind
            .split_at_checked(length)
            .ok_or("truncated ESP segment data")?;
        records.push(Record {
            address: u32::from_le_bytes(*address),
            data,
            at,
        });
        rest = behind;
    }
    Ok(records)
}

/// An image that is written anew, record behind record.
struct Written {
    bytes: Vec<u8>,
    count: u8,
    checksum: u8,
}

impl Written {
    fn record(&mut self, address: u32, data: &[u8]) -> Result<()> {
        self.bytes.extend(address.to_le_bytes());
        self.bytes.extend(u32::try_from(data.len())?.to_le_bytes());
        self.bytes.extend(data);
        self.checksum = data.iter().fold(self.checksum, |sum, octet| sum ^ octet);
        self.count = self.count.checked_add(1).ok_or("too many ESP segments")?;
        Ok(())
    }

    /// The image with its count, its sum at the end of a line of 16 and, where its header asks for one, its digest.
    fn end(mut self) -> Result<Vec<u8>> {
        *self.bytes.get_mut(1).ok_or("truncated ESP image header")? = self.count;
        let line = self.bytes.len().saturating_add(1).next_multiple_of(16);
        self.bytes.resize(line, 0);
        *self.bytes.last_mut().ok_or("an ESP image has octets")? = self.checksum;
        // `hash_appended` is the header's last octet.
        if self.bytes.get(IMAGE_HEADER.saturating_sub(1)) == Some(&1) {
            let digest = Sha256::digest(&self.bytes);
            self.bytes.extend(digest);
        }
        Ok(self.bytes)
    }
}

/// How many octets of a segment of `ram` go into a record with room for `room`, so that what is left of the way
/// behind it is nothing, or has room for a record more; none where the way is better filled without it.
fn taken(ram: usize, room: usize) -> usize {
    match room.checked_sub(ram) {
        // Cut 8 shorter it leaves the room of a header and of 4 or 8 octets, which those 8 give.
        Some(4 | 8) => ram.saturating_sub(HEADER),
        Some(_) => ram,
        None => room,
    }
}

/// `image` with each of its mapped segments, those of `window`, in its place. One whose segments lie there already is
/// given back as it is.
///
/// # Errors
/// It is no image, or a segment's place lies behind what is before it.
pub fn in_its_place(image: Vec<u8>, window: oer_build_chip_facts::Region) -> Result<Vec<u8>> {
    let records = records(&image)?;
    let place = |record: &Record<'_>| -> Result<Option<usize>> {
        Ok(
            match (window.origin()..window.end()).contains(&record.address) {
                true => Some(usize::try_from(
                    record.address.saturating_sub(window.origin()),
                )?),
                false => None,
            },
        )
    };
    let mut misplaced = false;
    for record in &records {
        misplaced |= place(record)?.is_some_and(|place| place != record.at);
    }
    if !misplaced {
        return Ok(image);
    }

    // The RAM's segments whole again, without the fillers, which have no address.
    let mut ram: Vec<(u32, Vec<u8>)> = Vec::new();
    for record in &records {
        if record.address == 0 || place(record)?.is_some() {
            continue;
        }
        match ram.last_mut() {
            Some((address, data))
                if u64::from(*address) + data.len() as u64 == u64::from(record.address) =>
            {
                data.extend(record.data);
            }
            _ => ram.push((record.address, record.data.to_vec())),
        }
    }
    let mut written = Written {
        bytes: image
            .get(..IMAGE_HEADER)
            .ok_or("truncated ESP image header")?
            .to_vec(),
        count: 0,
        checksum: CHECKSUM,
    };
    let mut ram = std::collections::VecDeque::from(ram);
    for record in &records {
        let Some(place) = place(record)? else {
            continue;
        };
        loop {
            let at = written.bytes.len().saturating_add(HEADER);
            let way = place
                .checked_sub(at)
                .ok_or("a mapped ESP segment has no place behind the one before it")?;
            if way == 0 {
                break;
            }
            let room = way
                .checked_sub(HEADER)
                .filter(|room| *room > 0)
                .ok_or("no ESP segment fits before the next mapped one")?;
            let length = ram.front().map_or(0, |(_, data)| taken(data.len(), room));
            if length == 0 {
                written.record(0, &vec![0; room])?;
                continue;
            }
            if let Some((address, mut data)) = ram.pop_front() {
                let rest = data.split_off(length);
                written.record(address, &data)?;
                if !rest.is_empty() {
                    ram.push_front((
                        address
                            .checked_add(u32::try_from(length)?)
                            .ok_or("an ESP segment ends past the addresses")?,
                        rest,
                    ));
                }
            }
        }
        written.record(record.address, record.data)?;
    }
    for (address, data) in ram {
        written.record(address, &data)?;
    }
    written.end()
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: u32 = 0x4000_0000;
    const RAM: u32 = 0x2f00_0000;

    fn window() -> oer_build_chip_facts::Region {
        oer_build_chip_profile::Profile::tracked("esp32s31")
            .unwrap()
            .facts
            .memory
            .unwrap()
            .flash_xip
    }

    fn image(records: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut header = vec![0; IMAGE_HEADER];
        header[0] = 0xe9;
        header[23] = 1;
        let mut written = Written {
            bytes: header,
            count: 0,
            checksum: CHECKSUM,
        };
        for (address, data) in records {
            written.record(*address, data).unwrap();
        }
        written.end().unwrap()
    }

    /// The octets of the RAM's segments by their addresses, those that differ from their neighbours.
    fn loaded(bytes: &[u8]) -> std::collections::BTreeMap<u32, u8> {
        let mut loaded = std::collections::BTreeMap::new();
        for record in records(bytes).unwrap() {
            if record.address >> 24 == RAM >> 24 {
                for (address, octet) in (record.address..).zip(record.data) {
                    assert!(
                        loaded.insert(address, *octet).is_none(),
                        "{address:#x} twice"
                    );
                }
            }
        }
        loaded
    }

    /// Whatever the way is and whatever fills it, in one segment of the RAM or in two that are apart, the second
    /// mapped segment comes to its place, every octet of the RAM is loaded once, and the image's sum and digest are right.
    #[test]
    fn a_misplaced_segment_comes_to_its_place_and_nothing_of_the_ram_is_lost() {
        let mapped = |place: u32| (WINDOW + place, vec![0x55; 0x40]);
        // The first mapped segment's octets begin at 0x20 and end at 0x60.
        let first = mapped(0x20);
        // At least a filler with one word in it, and the segment's own header.
        for way in (20..=80).step_by(4) {
            for sizes in (4..=72)
                .step_by(4)
                .flat_map(|size| [(size, 0), (size, 8), (4, size)])
            {
                let octets = |from: u32, size: usize| {
                    (from..).take(size).map(|at| at as u8).collect::<Vec<u8>>()
                };
                let ram: Vec<(u32, Vec<u8>)> = [
                    (RAM, octets(0, sizes.0)),
                    (RAM + 0x1000, octets(0x80, sizes.1)),
                ]
                .into_iter()
                .filter(|(_, data)| !data.is_empty())
                .collect();
                let second = mapped(0x60 + way);
                // As a packer leaves it that went too far.
                let mut left = vec![first.clone()];
                left.extend(ram);
                left.extend([(0, vec![0; 0x200]), second.clone()]);
                let before = image(&left);
                let after = in_its_place(before.clone(), window()).unwrap();
                let found = records(&after).unwrap();
                for (address, data) in [&first, &second] {
                    let record = found
                        .iter()
                        .find(|record| record.address == *address)
                        .unwrap();
                    assert_eq!(record.at, (address - WINDOW) as usize, "{way} {sizes:?}");
                    assert_eq!(record.data, data);
                }
                assert!(found.iter().all(|record| !record.data.is_empty()));
                assert_eq!(loaded(&after), loaded(&before), "{way} {sizes:?}");
                let (body, digest) = after.split_at(after.len() - 32);
                assert_eq!(Sha256::digest(body).as_slice(), digest);
                let sum = found.iter().flat_map(|record| record.data);
                let sum = sum.fold(CHECKSUM, |sum, octet| sum ^ octet);
                assert_eq!(body.last(), Some(&sum));
                assert_eq!(body.len() % 16, 0);
                // It is in place now, and stays as it is.
                assert_eq!(in_its_place(after.clone(), window()).unwrap(), after);
            }
        }
    }

    #[test]
    fn a_place_before_the_end_of_what_is_there_is_refused() {
        let overlaps = [
            (WINDOW + 0x20, vec![1; 0x40]),
            (WINDOW + 0x40, vec![2; 0x40]),
        ];
        assert!(in_its_place(image(&overlaps), window()).is_err());
        assert!(in_its_place(vec![0xe9, 1], window()).is_err());
    }
}
