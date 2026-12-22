//! Golden memory images of the AES operations.
//!
//! Each case runs one operation on host memory of its parts, filled with
//! one value, and compares every part with the fill and the listed words
//! (byte offsets from the instance's base) replaced. The images were
//! recorded from the operations as merged in 850f10d2e and are written out
//! here, so a later rewrite cannot pass by reading back its own error.

use super::{
    Accelerator,
    registers::{Engine, SIZE},
};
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
        let mut m_p: Vec<u32> = vec![0; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.disable_interrupt();
        }
        check("p", 0, &m_p, &[]);
    }
    {
        let mut m_p: Vec<u32> = vec![u32::MAX; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.disable_interrupt();
        }
        check("p", u32::MAX, &m_p, &[("p", 0x00b0, 0xfffffffe)]);
    }
}

#[test]
fn disable_dma() {
    {
        let mut m_p: Vec<u32> = vec![0; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.disable_dma();
        }
        check("p", 0, &m_p, &[]);
    }
    {
        let mut m_p: Vec<u32> = vec![u32::MAX; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.disable_dma();
        }
        check("p", u32::MAX, &m_p, &[("p", 0x0090, 0xfffffffe)]);
    }
}

#[test]
fn decrypt128() {
    {
        let mut m_p: Vec<u32> = vec![0; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.decrypt128();
        }
        check("p", 0, &m_p, &[("p", 0x0040, 0x00000004)]);
    }
    {
        let mut m_p: Vec<u32> = vec![u32::MAX; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.decrypt128();
        }
        check("p", u32::MAX, &m_p, &[("p", 0x0040, 0xffffffec)]);
    }
}

#[test]
fn encrypt128() {
    {
        let mut m_p: Vec<u32> = vec![0; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.encrypt128();
        }
        check("p", 0, &m_p, &[]);
    }
    {
        let mut m_p: Vec<u32> = vec![u32::MAX; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.encrypt128();
        }
        check("p", u32::MAX, &m_p, &[("p", 0x0040, 0xffffffe8)]);
    }
}

#[test]
fn disable_pseudo_rounds() {
    {
        let mut m_p: Vec<u32> = vec![0; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.disable_pseudo_rounds();
        }
        check("p", 0, &m_p, &[]);
    }
    {
        let mut m_p: Vec<u32> = vec![u32::MAX; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.disable_pseudo_rounds();
        }
        check("p", u32::MAX, &m_p, &[("p", 0x00d0, 0xfffffffe)]);
    }
}

#[test]
fn hold() {
    {
        let mut m_p: Vec<u32> = vec![0; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.hold();
        }
        check("p", 0, &m_p, &[]);
    }
    {
        let mut m_p: Vec<u32> = vec![u32::MAX; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.hold();
        }
        check("p", u32::MAX, &m_p, &[("p", 0x00d4, 0xfffffffe)]);
    }
}

#[test]
fn start() {
    {
        let mut m_p: Vec<u32> = vec![0; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.start();
        }
        check("p", 0, &m_p, &[("p", 0x0048, 0x00000001)]);
    }
    {
        let mut m_p: Vec<u32> = vec![u32::MAX; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.start();
        }
        check("p", u32::MAX, &m_p, &[("p", 0x0048, 0x00000001)]);
    }
}

#[test]
fn write_key() {
    {
        let mut m_p: Vec<u32> = vec![0; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.write_key(&[
                0x0102_0304,
                0x0506_0708,
                0x090a_0b0c,
                0x0d0e_0f10,
                0x1112_1314,
                0x1516_1718,
                0x191a_1b1c,
                0x1d1e_1f20,
            ]);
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
        let mut m_p: Vec<u32> = vec![u32::MAX; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.write_key(&[
                0x0102_0304,
                0x0506_0708,
                0x090a_0b0c,
                0x0d0e_0f10,
                0x1112_1314,
                0x1516_1718,
                0x191a_1b1c,
                0x1d1e_1f20,
            ]);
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
        let mut m_p: Vec<u32> = vec![0; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.write_block(&[0xa1a2_a3a4, 0xb1b2_b3b4, 0xc1c2_c3c4, 0xd1d2_d3d4]);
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
        let mut m_p: Vec<u32> = vec![u32::MAX; SIZE.div_ceil(4)];
        {
            let mut p = Accelerator::new(Engine::host(&mut m_p).expect("memory holds the part"));
            p.write_block(&[0xa1a2_a3a4, 0xb1b2_b3b4, 0xc1c2_c3c4, 0xd1d2_d3d4]);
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
fn the_state_and_the_block_are_read_where_they_lie() {
    let mut words: Vec<u32> = (0..u32::try_from(SIZE / 4).unwrap()).collect();
    let accelerator = Accelerator::new(Engine::host(&mut words).expect("memory holds the part"));
    assert_eq!(accelerator.state().get(), (0x4c / 4) & 0b11);
    assert_eq!(accelerator.read_block(), [12, 13, 14, 15]);
}
