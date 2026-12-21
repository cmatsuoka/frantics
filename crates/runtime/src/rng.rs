const SEED: [u16; 56] = [
    0xDD23, 0x9533, 0xF3CD, 0x4BC2, 0xF7E2, 0xA2DF, 0xAA70, 0x60AA, 0x144B, 0x8948, 0x192A, 0x6B0D,
    0x9E0B, 0xFBF1, 0x8607, 0x465D, 0xEAF4, 0x69FD, 0x6C44, 0x1B27, 0xDB71, 0xE38F, 0xABB4, 0xDC47,
    0x0FDE, 0x4D8E, 0xFC7D, 0x8D38, 0x5948, 0xE36F, 0xAA22, 0x2F26, 0x43FA, 0xB5A5, 0x20EB, 0xED85,
    0xF5C3, 0x819F, 0x2D9C, 0xB26D, 0xE92B, 0x97D5, 0x3DA1, 0x89ED, 0xE3F4, 0x74B5, 0x002C, 0xD35F,
    0x3B08, 0x0DF5, 0xF27E, 0xC270, 0x2589, 0x2E8B, 0x6352, 0xDA2D,
];

pub const TABLE_LEN: usize = 56;
pub const TAP_I: u8 = 24;
pub const TAP_J: u8 = 55;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rng {
    table: [u16; TABLE_LEN],
    i: u8,
    j: u8,
}

impl Default for Rng {
    fn default() -> Self {
        Self::new()
    }
}

impl Rng {
    pub const fn new() -> Self {
        Self {
            table: SEED,
            i: TAP_I,
            j: TAP_J,
        }
    }

    pub const fn tap_indices(&self) -> (u8, u8) {
        (self.i, self.j)
    }

    pub fn next_u16(&mut self) -> u16 {
        let out = self.table[self.j as usize].wrapping_add(self.table[self.i as usize]);
        self.table[self.j as usize] = out;
        self.j = if self.j + 1 == TABLE_LEN as u8 {
            0
        } else {
            self.j + 1
        };
        self.i = if self.i + 1 == TABLE_LEN as u8 {
            0
        } else {
            self.i + 1
        };
        out
    }

    pub fn next_below(&mut self, modulus: u16) -> u16 {
        self.next_u16() % modulus
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_outputs_match_the_worked_check() {
        let mut rng = Rng::new();
        let head: [u16; 16] = [
            0xEA0B, 0x2AB1, 0x91B0, 0x8105, 0xA50A, 0xDB51, 0x4D01, 0xD996, 0xA4A4, 0xC9F0, 0xAA33,
            0x06AF, 0x60D0, 0x1FAA, 0x298D, 0x3874,
        ];
        for expected in head {
            assert_eq!(rng.next_u16(), expected);
        }
    }

    #[test]
    fn taps_keep_the_constant_lag() {
        let mut rng = Rng::new();
        for _ in 0..200 {
            let (i, j) = rng.tap_indices();
            assert_eq!(j, (i + 31) % TABLE_LEN as u8);
            rng.next_u16();
        }
    }

    #[test]
    fn modulo_consumes_one_output() {
        let mut a = Rng::new();
        let mut b = Rng::new();
        assert_eq!(a.next_below(6), 0xEA0B % 6);
        assert_eq!(b.next_u16(), 0xEA0B);
        assert_eq!(a.next_u16(), b.next_u16());
    }
}
