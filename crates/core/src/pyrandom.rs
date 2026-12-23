//! The parts of CPython's `random.Random` the file format depends on.
//!
//! The cipher picks its operation order and swaps with Python's Mersenne Twister,
//! so decrypting existing files means reproducing it draw for draw: integer
//! seeding, `randint` through `_randbelow`, and `shuffle`.

const N: usize = 624;
const M: usize = 397;

pub(crate) struct PyRandom {
    state: [u32; N],
    index: usize,
}

impl PyRandom {
    /// `random.Random(seed)`
    pub(crate) fn new(seed: u128) -> Self {
        // Python feeds only the significant 32-bit digits, least significant first.
        let digits: [u32; 4] = core::array::from_fn(|i| (seed >> (32 * i)) as u32);
        let used = digits.iter().rposition(|&d| d != 0).map_or(1, |i| i + 1);
        let key = &digits[..used];

        let mut s = [0u32; N];
        s[0] = 19650218;
        for i in 1..N {
            s[i] = 1812433253u32.wrapping_mul(s[i - 1] ^ (s[i - 1] >> 30)).wrapping_add(i as u32);
        }
        let (mut i, mut j) = (1, 0);
        for _ in 0..N {
            s[i] = (s[i] ^ (s[i - 1] ^ (s[i - 1] >> 30)).wrapping_mul(1664525))
                .wrapping_add(key[j])
                .wrapping_add(j as u32);
            i += 1;
            j = (j + 1) % key.len();
            if i == N {
                s[0] = s[N - 1];
                i = 1;
            }
        }
        for _ in 0..N - 1 {
            s[i] = (s[i] ^ (s[i - 1] ^ (s[i - 1] >> 30)).wrapping_mul(1566083941)).wrapping_sub(i as u32);
            i += 1;
            if i == N {
                s[0] = s[N - 1];
                i = 1;
            }
        }
        s[0] = 0x8000_0000;
        PyRandom { state: s, index: N }
    }

    fn next_u32(&mut self) -> u32 {
        if self.index == N {
            for k in 0..N {
                let y = (self.state[k] & 0x8000_0000) | (self.state[(k + 1) % N] & 0x7fff_ffff);
                let mag = if y & 1 == 1 { 0x9908_b0df } else { 0 };
                self.state[k] = self.state[(k + M) % N] ^ (y >> 1) ^ mag;
            }
            self.index = 0;
        }
        let mut y = self.state[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }

    /// `_randbelow(n)`, which is also `randint(0, n - 1)`.
    pub(crate) fn below(&mut self, n: u32) -> usize {
        let bits = 32 - n.leading_zeros();
        loop {
            let r = self.next_u32() >> (32 - bits);
            if r < n {
                return r as usize;
            }
        }
    }

    /// `random.shuffle(items)`
    pub(crate) fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            items.swap(i, self.below(i as u32 + 1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn matches_cpython() {
        for line in include_str!("../tests/fixtures/prng.txt").lines().filter(|l| !l.starts_with('#')) {
            let f: Vec<&str> = line.split(' ').collect();
            let mut rng = PyRandom::new(u128::from_str_radix(f[0], 16).unwrap());
            let draws: Vec<u8> = (0..700).flat_map(|_| (rng.below(1024) as u16).to_le_bytes()).collect();
            let hash: String = Sha256::digest(&draws).iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(hash, f[1], "seed {}", f[0]);
            let (mut three, mut two) = (['0', '1', '2'], ['0', '1']);
            rng.shuffle(&mut three);
            rng.shuffle(&mut two);
            assert_eq!(three.iter().collect::<String>(), f[2]);
            assert_eq!(two.iter().collect::<String>(), f[3]);
        }
    }
}
