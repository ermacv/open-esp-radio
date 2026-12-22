//! Golden memory images of the AES operations.
//!
//! Each case runs one operation on host memory of its parts, filled with
//! one value, and compares every part with the fill and the listed words
//! (byte offsets from the instance's base) replaced. The images were
//! recorded from the operations as merged in 850f10d2e and are written out
//! here, so a later rewrite cannot pass by reading back its own error.

use super::ops;
use oer_chips_esp32s31_pac::{aes, hp_sys_clkrst, instances};
use std::{vec, vec::Vec};

/// Compare `memory`, filled with `fill`, with the fill and the words that
/// `changed` lists for `part` replaced.
fn check(part: &str, fill: u32, memory: &[u32], changed: &[(&str, usize, u32)]) {
    for (index, got) in memory.iter().enumerate() {
        let want = changed
            .iter()
            .find(|(name, offset, _)| *name == part && offset / 4 == index)
            .map_or(fill, |&(_, _, value)| value);
        assert_eq!(
            *got,
            want,
            "{part} word {:#06x} from fill {fill:#010x}: {got:#010x}, expected {want:#010x}",
            index * 4
        );
    }
}

#[test]
fn disable_interrupt() {
    {
        let mut m_p: Vec<u32> = vec![0; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::disable_interrupt(&mut p);
        }
        check("p", 0, &m_p, &[]);
    }
    {
        let mut m_p: Vec<u32> = vec![u32::MAX; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::disable_interrupt(&mut p);
        }
        check("p", u32::MAX, &m_p, &[("p", 0x00b0, 0xfffffffe)]);
    }
}

#[test]
fn disable_dma() {
    {
        let mut m_p: Vec<u32> = vec![0; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::disable_dma(&mut p);
        }
        check("p", 0, &m_p, &[]);
    }
    {
        let mut m_p: Vec<u32> = vec![u32::MAX; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::disable_dma(&mut p);
        }
        check("p", u32::MAX, &m_p, &[("p", 0x0090, 0xfffffffe)]);
    }
}

#[test]
fn decrypt128() {
    {
        let mut m_p: Vec<u32> = vec![0; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::decrypt128(&mut p);
        }
        check("p", 0, &m_p, &[("p", 0x0040, 0x00000004)]);
    }
    {
        let mut m_p: Vec<u32> = vec![u32::MAX; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::decrypt128(&mut p);
        }
        check("p", u32::MAX, &m_p, &[("p", 0x0040, 0xffffffec)]);
    }
}

#[test]
fn encrypt128() {
    {
        let mut m_p: Vec<u32> = vec![0; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::encrypt128(&mut p);
        }
        check("p", 0, &m_p, &[]);
    }
    {
        let mut m_p: Vec<u32> = vec![u32::MAX; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::encrypt128(&mut p);
        }
        check("p", u32::MAX, &m_p, &[("p", 0x0040, 0xffffffe8)]);
    }
}

#[test]
fn disable_pseudo_rounds() {
    {
        let mut m_p: Vec<u32> = vec![0; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::disable_pseudo_rounds(&mut p);
        }
        check("p", 0, &m_p, &[]);
    }
    {
        let mut m_p: Vec<u32> = vec![u32::MAX; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::disable_pseudo_rounds(&mut p);
        }
        check("p", u32::MAX, &m_p, &[("p", 0x00d0, 0xfffffffe)]);
    }
}

#[test]
fn hold() {
    {
        let mut m_p: Vec<u32> = vec![0; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::hold(&mut p);
        }
        check("p", 0, &m_p, &[]);
    }
    {
        let mut m_p: Vec<u32> = vec![u32::MAX; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::hold(&mut p);
        }
        check("p", u32::MAX, &m_p, &[("p", 0x00d4, 0xfffffffe)]);
    }
}

#[test]
fn start() {
    {
        let mut m_p: Vec<u32> = vec![0; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::start(&mut p);
        }
        check("p", 0, &m_p, &[("p", 0x0048, 0x00000001)]);
    }
    {
        let mut m_p: Vec<u32> = vec![u32::MAX; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::start(&mut p);
        }
        check("p", u32::MAX, &m_p, &[("p", 0x0048, 0x00000001)]);
    }
}

#[test]
fn write_key() {
    {
        let mut m_p: Vec<u32> = vec![0; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::write_key(
                &mut p,
                &[
                    0x0102_0304,
                    0x0506_0708,
                    0x090a_0b0c,
                    0x0d0e_0f10,
                    0x1112_1314,
                    0x1516_1718,
                    0x191a_1b1c,
                    0x1d1e_1f20,
                ],
            );
        }
        check(
            "p",
            0,
            &m_p,
            &[
                ("p", 0x0000, 0x01020304),
                ("p", 0x0004, 0x05060708),
                ("p", 0x0008, 0x090a0b0c),
                ("p", 0x000c, 0x0d0e0f10),
                ("p", 0x0010, 0x11121314),
                ("p", 0x0014, 0x15161718),
                ("p", 0x0018, 0x191a1b1c),
                ("p", 0x001c, 0x1d1e1f20),
            ],
        );
    }
    {
        let mut m_p: Vec<u32> = vec![u32::MAX; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::write_key(
                &mut p,
                &[
                    0x0102_0304,
                    0x0506_0708,
                    0x090a_0b0c,
                    0x0d0e_0f10,
                    0x1112_1314,
                    0x1516_1718,
                    0x191a_1b1c,
                    0x1d1e_1f20,
                ],
            );
        }
        check(
            "p",
            u32::MAX,
            &m_p,
            &[
                ("p", 0x0000, 0x01020304),
                ("p", 0x0004, 0x05060708),
                ("p", 0x0008, 0x090a0b0c),
                ("p", 0x000c, 0x0d0e0f10),
                ("p", 0x0010, 0x11121314),
                ("p", 0x0014, 0x15161718),
                ("p", 0x0018, 0x191a1b1c),
                ("p", 0x001c, 0x1d1e1f20),
            ],
        );
    }
}

#[test]
fn write_block() {
    {
        let mut m_p: Vec<u32> = vec![0; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::write_block(
                &mut p,
                &[0xa1a2_a3a4, 0xb1b2_b3b4, 0xc1c2_c3c4, 0xd1d2_d3d4],
            );
        }
        check(
            "p",
            0,
            &m_p,
            &[
                ("p", 0x0020, 0xa1a2a3a4),
                ("p", 0x0024, 0xb1b2b3b4),
                ("p", 0x0028, 0xc1c2c3c4),
                ("p", 0x002c, 0xd1d2d3d4),
            ],
        );
    }
    {
        let mut m_p: Vec<u32> = vec![u32::MAX; instances::aes::SIZE.div_ceil(4)];
        {
            let mut p = aes::AesProgram::host(&mut m_p).expect("memory holds the part");
            ops::write_block(
                &mut p,
                &[0xa1a2_a3a4, 0xb1b2_b3b4, 0xc1c2_c3c4, 0xd1d2_d3d4],
            );
        }
        check(
            "p",
            u32::MAX,
            &m_p,
            &[
                ("p", 0x0020, 0xa1a2a3a4),
                ("p", 0x0024, 0xb1b2b3b4),
                ("p", 0x0028, 0xc1c2c3c4),
                ("p", 0x002c, 0xd1d2d3d4),
            ],
        );
    }
}

#[test]
fn enable_clock() {
    {
        let mut m_c: Vec<u32> = vec![0; instances::hp_sys_clkrst::SIZE.div_ceil(4)];
        {
            let mut c = hp_sys_clkrst::CryptoClock::host(&mut m_c).expect("memory holds the part");
            ops::enable_clock(&mut c);
        }
        check("c", 0, &m_c, &[("c", 0x0058, 0x00000010)]);
    }
    {
        let mut m_c: Vec<u32> = vec![u32::MAX; instances::hp_sys_clkrst::SIZE.div_ceil(4)];
        {
            let mut c = hp_sys_clkrst::CryptoClock::host(&mut m_c).expect("memory holds the part");
            ops::enable_clock(&mut c);
        }
        check("c", u32::MAX, &m_c, &[]);
    }
}

#[test]
fn disable_clock() {
    {
        let mut m_c: Vec<u32> = vec![0; instances::hp_sys_clkrst::SIZE.div_ceil(4)];
        {
            let mut c = hp_sys_clkrst::CryptoClock::host(&mut m_c).expect("memory holds the part");
            ops::disable_clock(&mut c);
        }
        check("c", 0, &m_c, &[]);
    }
    {
        let mut m_c: Vec<u32> = vec![u32::MAX; instances::hp_sys_clkrst::SIZE.div_ceil(4)];
        {
            let mut c = hp_sys_clkrst::CryptoClock::host(&mut m_c).expect("memory holds the part");
            ops::disable_clock(&mut c);
        }
        check("c", u32::MAX, &m_c, &[("c", 0x0058, 0xffffffef)]);
    }
}

#[test]
fn assert_reset() {
    {
        let mut m_c: Vec<u32> = vec![0; instances::hp_sys_clkrst::SIZE.div_ceil(4)];
        {
            let mut c = hp_sys_clkrst::CryptoClock::host(&mut m_c).expect("memory holds the part");
            ops::assert_reset(&mut c);
        }
        check("c", 0, &m_c, &[("c", 0x0058, 0x00000020)]);
    }
    {
        let mut m_c: Vec<u32> = vec![u32::MAX; instances::hp_sys_clkrst::SIZE.div_ceil(4)];
        {
            let mut c = hp_sys_clkrst::CryptoClock::host(&mut m_c).expect("memory holds the part");
            ops::assert_reset(&mut c);
        }
        check("c", u32::MAX, &m_c, &[]);
    }
}

#[test]
fn release_reset() {
    {
        let mut m_c: Vec<u32> = vec![0; instances::hp_sys_clkrst::SIZE.div_ceil(4)];
        {
            let mut c = hp_sys_clkrst::CryptoClock::host(&mut m_c).expect("memory holds the part");
            ops::release_reset(&mut c);
        }
        check("c", 0, &m_c, &[]);
    }
    {
        let mut m_c: Vec<u32> = vec![u32::MAX; instances::hp_sys_clkrst::SIZE.div_ceil(4)];
        {
            let mut c = hp_sys_clkrst::CryptoClock::host(&mut m_c).expect("memory holds the part");
            ops::release_reset(&mut c);
        }
        check("c", u32::MAX, &m_c, &[("c", 0x0058, 0xffffffdf)]);
    }
}

#[test]
fn release_parent_resets() {
    {
        let mut m_c: Vec<u32> = vec![0; instances::hp_sys_clkrst::SIZE.div_ceil(4)];
        {
            let mut c = hp_sys_clkrst::CryptoClock::host(&mut m_c).expect("memory holds the part");
            ops::release_parent_resets(&mut c);
        }
        check("c", 0, &m_c, &[]);
    }
    {
        let mut m_c: Vec<u32> = vec![u32::MAX; instances::hp_sys_clkrst::SIZE.div_ceil(4)];
        {
            let mut c = hp_sys_clkrst::CryptoClock::host(&mut m_c).expect("memory holds the part");
            ops::release_parent_resets(&mut c);
        }
        check("c", u32::MAX, &m_c, &[("c", 0x0058, 0xfffff7fd)]);
    }
}
