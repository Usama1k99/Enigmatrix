//! What happens to one 1024x1024 block once its subkey is known.
//!
//! The format defines three steps in a key-dependent order: XOR with the subkey
//! `K`, modular add/subtract of `K` and its transpose, and 512 row plus 512 column
//! swaps. Done literally that is a dozen passes and over a thousand strided swaps
//! per block. The same result comes from much less work:
//!
//! * the swaps are the same for every block, so they collapse into one row
//!   permutation and one column permutation (which commute, so the format's
//!   "rows or columns first" choice has no effect);
//! * `+K` then `-K^T` is one pointwise step, as is a neighbouring XOR;
//! * everything runs in place over 64-row bands, so the transpose needs 64 KB of
//!   scratch instead of a second megabyte.

use crate::pyrandom::PyRandom;
use crate::{BLOCK_SIZE, MATRIX_SIZE};

const SWAPS: usize = 512;
/// Rows handled together: one cache line of each subkey row per transposed band.
const BAND: usize = 64;
/// Rows per byte-transpose tile.
const TILE: usize = 16;

pub(crate) type Scratch = [u8; BAND * MATRIX_SIZE];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Permute,
    Xor,
    Modular,
}

/// The steps between which no byte moves, as one pass.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pointwise {
    Nothing,
    Xor,
    Modular,
    XorModular,
    ModularXor,
}

impl Pointwise {
    fn of(steps: &[Step]) -> Self {
        match steps {
            [] => Self::Nothing,
            [Step::Xor] => Self::Xor,
            [Step::Modular] => Self::Modular,
            [Step::Xor, Step::Modular] => Self::XorModular,
            [Step::Modular, Step::Xor] => Self::ModularXor,
            _ => unreachable!("each step happens once"),
        }
    }

    fn uses_transpose(self) -> bool {
        !matches!(self, Self::Nothing | Self::Xor)
    }
}

/// One direction (encrypt or decrypt) of the block transform for one key.
#[derive(Clone)]
pub(crate) struct Transform {
    before: Pointwise,
    after: Pointwise,
    /// Modular step is `+K - K^T` when set, `-K + K^T` otherwise.
    add_key: bool,
    /// New row/column `i` is old row/column `source[i]`.
    rows: [u16; MATRIX_SIZE],
    cols: [u16; MATRIX_SIZE],
}

/// Build the (encrypt, decrypt) pair from the two seeds in the primary hash.
pub(crate) fn transforms(seed1: u128, seed2: u128) -> (Transform, Transform) {
    let mut steps = [Step::Permute, Step::Xor, Step::Modular];
    PyRandom::new(seed1).shuffle(&mut steps);

    let mut rng = PyRandom::new(seed2);
    let mut permutation = || {
        let mut source: [u16; MATRIX_SIZE] = core::array::from_fn(|i| i as u16);
        for _ in 0..SWAPS {
            let (a, b) = (rng.below(MATRIX_SIZE as u32), rng.below(MATRIX_SIZE as u32));
            source.swap(a, b);
        }
        source
    };
    let (rows, cols) = (permutation(), permutation());
    let mut add_first = [true, false];
    rng.shuffle(&mut add_first);
    // The format then shuffles "rows first / columns first"; it can't matter.

    let build = |steps: [Step; 3], add_key, rows, cols| {
        let at = steps.iter().position(|&s| s == Step::Permute).unwrap();
        Transform { before: Pointwise::of(&steps[..at]), after: Pointwise::of(&steps[at + 1..]), add_key, rows, cols }
    };
    let encrypt = build(steps, add_first[0], rows, cols);
    steps.reverse();
    let decrypt = build(steps, !add_first[0], invert(&rows), invert(&cols));
    (encrypt, decrypt)
}

fn invert(source: &[u16; MATRIX_SIZE]) -> [u16; MATRIX_SIZE] {
    let mut inverse = [0; MATRIX_SIZE];
    for (i, &s) in source.iter().enumerate() {
        inverse[s as usize] = i as u16;
    }
    inverse
}

impl Transform {
    pub(crate) fn apply(&self, data: &mut [u8], key: &[u8], scratch: &mut Scratch) {
        let data: &mut [u8; BLOCK_SIZE] = data.try_into().expect("one whole block");
        let key: &[u8; BLOCK_SIZE] = key.try_into().expect("one whole subkey");
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 was just detected.
            return unsafe { self.apply_avx2(data, key, scratch) };
        }
        self.apply_with::<Portable>(data, key, scratch)
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn apply_avx2(&self, data: &mut [u8; BLOCK_SIZE], key: &[u8; BLOCK_SIZE], scratch: &mut Scratch) {
        self.apply_with::<Avx2>(data, key, scratch)
    }

    #[inline(always)]
    fn apply_with<T: Tiles>(&self, data: &mut [u8; BLOCK_SIZE], key: &[u8; BLOCK_SIZE], scratch: &mut Scratch) {
        if self.before != Pointwise::Nothing {
            for at in (0..MATRIX_SIZE).step_by(BAND) {
                let band = &mut data[at * MATRIX_SIZE..][..BAND * MATRIX_SIZE];
                self.combine::<T>(self.before, band, key, at, scratch);
                self.permute_columns::<T>(band, scratch);
            }
        }
        self.permute_rows(data);
        if self.after != Pointwise::Nothing {
            for at in (0..MATRIX_SIZE).step_by(BAND) {
                let band = &mut data[at * MATRIX_SIZE..][..BAND * MATRIX_SIZE];
                if self.before == Pointwise::Nothing {
                    self.permute_columns::<T>(band, scratch);
                }
                self.combine::<T>(self.after, band, key, at, scratch);
            }
        }
    }

    /// Pointwise steps on the band of rows starting at `at`.
    #[inline(always)]
    fn combine<T: Tiles>(
        &self,
        op: Pointwise,
        band: &mut [u8],
        key: &[u8; BLOCK_SIZE],
        at: usize,
        turned: &mut Scratch,
    ) {
        let rows = &key[at * MATRIX_SIZE..][..BAND * MATRIX_SIZE];
        if op.uses_transpose() {
            transpose_band::<T>(key, at, turned);
        }
        // `x + K - K^T`, or its mirror image by swapping the two operands.
        let (plus, minus): (&[u8], &[u8]) = if self.add_key { (rows, turned) } else { (turned, rows) };
        macro_rules! each {
            (|$x:ident, $k:ident, $p:ident, $m:ident| $e:expr) => {
                for ((($x, &$k), &$p), &$m) in band.iter_mut().zip(rows).zip(plus).zip(minus) {
                    *$x = $e;
                }
            };
        }
        match op {
            Pointwise::Nothing => {}
            Pointwise::Xor => band.iter_mut().zip(rows).for_each(|(x, k)| *x ^= k),
            Pointwise::Modular => each!(|x, _k, p, m| x.wrapping_add(p).wrapping_sub(m)),
            Pointwise::XorModular => each!(|x, k, p, m| (*x ^ k).wrapping_add(p).wrapping_sub(m)),
            Pointwise::ModularXor => each!(|x, k, p, m| x.wrapping_add(p).wrapping_sub(m) ^ k),
        }
    }

    /// Move columns by transposing 16 rows at a time, so a column is one 16-byte load.
    #[inline(always)]
    fn permute_columns<T: Tiles>(&self, band: &mut [u8], scratch: &mut Scratch) {
        let columns: &mut [u8; TILE * MATRIX_SIZE] = scratch.first_chunk_mut().unwrap();
        let columns = columns.as_mut_ptr();
        for rows in band.chunks_exact_mut(TILE * MATRIX_SIZE) {
            let rows = rows.as_mut_ptr();
            let step = T::COUNT * TILE;
            for c in (0..MATRIX_SIZE).step_by(step) {
                // SAFETY: tile `t` covers columns `c + 16t..c + 16t + 16`, below
                // MATRIX_SIZE, of the 16 rows in `rows`; `columns` is the same size.
                unsafe {
                    T::transpose(
                        |t, r| rows.add(r * MATRIX_SIZE + c + t * TILE),
                        |t, i| columns.add((c + t * TILE + i) * TILE),
                    );
                }
            }
            for c in (0..MATRIX_SIZE).step_by(step) {
                // SAFETY: as above, and `cols` is a permutation of 0..MATRIX_SIZE.
                unsafe {
                    T::transpose(
                        |t, i| columns.add(self.cols[c + t * TILE + i] as usize * TILE),
                        |t, r| rows.add(r * MATRIX_SIZE + c + t * TILE),
                    );
                }
            }
        }
    }

    /// Move rows in place by walking each cycle of the permutation.
    #[inline(always)]
    fn permute_rows(&self, data: &mut [u8; BLOCK_SIZE]) {
        let mut done = [false; MATRIX_SIZE];
        let mut held = [0u8; MATRIX_SIZE];
        for start in 0..MATRIX_SIZE {
            let mut to = start;
            let mut from = self.rows[start] as usize;
            if done[start] || from == start {
                continue;
            }
            held.copy_from_slice(&data[start * MATRIX_SIZE..][..MATRIX_SIZE]);
            while from != start {
                data.copy_within(from * MATRIX_SIZE..(from + 1) * MATRIX_SIZE, to * MATRIX_SIZE);
                done[to] = true;
                to = from;
                from = self.rows[to] as usize;
            }
            done[to] = true;
            data[to * MATRIX_SIZE..][..MATRIX_SIZE].copy_from_slice(&held);
        }
    }
}

/// `out` becomes rows `at..at + BAND` of the transposed subkey.
#[inline(always)]
fn transpose_band<T: Tiles>(key: &[u8; BLOCK_SIZE], at: usize, out: &mut Scratch) {
    assert!(at + BAND <= MATRIX_SIZE);
    let out = out.as_mut_ptr();
    for r in (0..MATRIX_SIZE).step_by(TILE) {
        for c in (0..BAND).step_by(T::COUNT * TILE) {
            // SAFETY: reads rows `r..r + 16`, columns `at + c + 16t..` of `key`, and
            // writes the mirrored spot in `out`; both stay inside their matrix.
            unsafe {
                T::transpose(
                    |t, i| key.as_ptr().add((r + i) * MATRIX_SIZE + at + c + t * TILE),
                    |t, i| out.add((c + t * TILE + i) * MATRIX_SIZE + r),
                );
            }
        }
    }
}

/// Transposes 16x16 byte tiles, `COUNT` of them per instruction.
///
/// Pointers rather than slices: a bounds check per 16-byte row made this, the
/// hottest loop after hashing, five times slower. Callers vouch for whole tiles.
trait Tiles {
    const COUNT: usize;
    /// Row `i` of tile `t` is read from `from(t, i)`, and row `i` of its transpose
    /// written to `to(t, i)`.
    ///
    /// # Safety
    /// Every pointer must be valid for 16 bytes, reads and writes must not overlap,
    /// and the CPU must support the implementation.
    unsafe fn transpose(from: impl Fn(usize, usize) -> *const u8, to: impl Fn(usize, usize) -> *mut u8);
}

struct Portable;

impl Tiles for Portable {
    const COUNT: usize = 1;

    #[inline(always)]
    unsafe fn transpose(from: impl Fn(usize, usize) -> *const u8, to: impl Fn(usize, usize) -> *mut u8) {
        // SAFETY: promised by the caller.
        unsafe {
            let mut m: [[u8; TILE]; TILE] = core::array::from_fn(|i| from(0, i).cast::<[u8; TILE]>().read());
            // Four rounds of interleaving row `i` with row `i + 8` transpose a tile.
            for _ in 0..4 {
                m = core::array::from_fn(|i| {
                    let (a, b, half) = (m[i / 2], m[i / 2 + 8], i % 2 * 8);
                    core::array::from_fn(|j| if j % 2 == 0 { a[half + j / 2] } else { b[half + j / 2] })
                });
            }
            for (i, row) in m.into_iter().enumerate() {
                to(0, i).cast::<[u8; TILE]>().write(row);
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
struct Avx2;

#[cfg(target_arch = "x86_64")]
impl Tiles for Avx2 {
    const COUNT: usize = 2;

    #[inline(always)]
    unsafe fn transpose(from: impl Fn(usize, usize) -> *const u8, to: impl Fn(usize, usize) -> *mut u8) {
        use core::arch::x86_64::*;
        // SAFETY: promised by the caller.
        unsafe {
            let load = |i| {
                let (a, b) = (_mm_loadu_si128(from(0, i).cast()), _mm_loadu_si128(from(1, i).cast()));
                _mm256_inserti128_si256::<1>(_mm256_castsi128_si256(a), b)
            };
            macro_rules! each16 {
                (|$i:ident| $e:expr) => {
                    [
                        {
                            let $i = 0;
                            $e
                        },
                        {
                            let $i = 1;
                            $e
                        },
                        {
                            let $i = 2;
                            $e
                        },
                        {
                            let $i = 3;
                            $e
                        },
                        {
                            let $i = 4;
                            $e
                        },
                        {
                            let $i = 5;
                            $e
                        },
                        {
                            let $i = 6;
                            $e
                        },
                        {
                            let $i = 7;
                            $e
                        },
                        {
                            let $i = 8;
                            $e
                        },
                        {
                            let $i = 9;
                            $e
                        },
                        {
                            let $i = 10;
                            $e
                        },
                        {
                            let $i = 11;
                            $e
                        },
                        {
                            let $i = 12;
                            $e
                        },
                        {
                            let $i = 13;
                            $e
                        },
                        {
                            let $i = 14;
                            $e
                        },
                        {
                            let $i = 15;
                            $e
                        },
                    ]
                };
            }
            macro_rules! interleave {
                ($m:ident) => {
                    each16!(|i| {
                        let (a, b) = ($m[i / 2], $m[i / 2 + 8]);
                        if i % 2 == 0 { _mm256_unpacklo_epi8(a, b) } else { _mm256_unpackhi_epi8(a, b) }
                    })
                };
            }
            let m: [__m256i; TILE] = each16!(|i| load(i));
            let m: [__m256i; TILE] = interleave!(m);
            let m: [__m256i; TILE] = interleave!(m);
            let m: [__m256i; TILE] = interleave!(m);
            let m: [__m256i; TILE] = interleave!(m);
            for (i, row) in m.into_iter().enumerate() {
                _mm_storeu_si128(to(0, i).cast(), _mm256_castsi256_si128(row));
                _mm_storeu_si128(to(1, i).cast(), _mm256_extracti128_si256::<1>(row));
            }
        }
    }
}
