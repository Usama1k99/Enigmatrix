//! The hash chain behind every subkey, run on several blocks at once.
//!
//! A subkey is `h1^h0 || h2^h1 || ...` with `h[i+1] = SHA-512(h[i])`. One chain
//! can't be split up, but the chains of different blocks are independent, so a
//! SIMD register can advance 4 (AVX2) or 8 (AVX-512) of them in lockstep.
//!
//! Every message here is exactly one 64-byte digest, so it always fills a single
//! SHA-512 block with constant padding, and digests stay as native words between
//! steps instead of going through bytes.

use crate::BLOCK_SIZE;

const IV: [u64; 8] = [
    0x6a09e667f3bcc908,
    0xbb67ae8584caa73b,
    0x3c6ef372fe94f82b,
    0xa54ff53a5f1d36f1,
    0x510e527fade682d1,
    0x9b05688c2b3e6c1f,
    0x1f83d9abfb41bd6b,
    0x5be0cd19137e2179,
];

#[rustfmt::skip]
const K: [u64; 80] = [
    0x428a2f98d728ae22, 0x7137449123ef65cd, 0xb5c0fbcfec4d3b2f, 0xe9b5dba58189dbbc, 0x3956c25bf348b538,
    0x59f111f1b605d019, 0x923f82a4af194f9b, 0xab1c5ed5da6d8118, 0xd807aa98a3030242, 0x12835b0145706fbe,
    0x243185be4ee4b28c, 0x550c7dc3d5ffb4e2, 0x72be5d74f27b896f, 0x80deb1fe3b1696b1, 0x9bdc06a725c71235,
    0xc19bf174cf692694, 0xe49b69c19ef14ad2, 0xefbe4786384f25e3, 0x0fc19dc68b8cd5b5, 0x240ca1cc77ac9c65,
    0x2de92c6f592b0275, 0x4a7484aa6ea6e483, 0x5cb0a9dcbd41fbd4, 0x76f988da831153b5, 0x983e5152ee66dfab,
    0xa831c66d2db43210, 0xb00327c898fb213f, 0xbf597fc7beef0ee4, 0xc6e00bf33da88fc2, 0xd5a79147930aa725,
    0x06ca6351e003826f, 0x142929670a0e6e70, 0x27b70a8546d22ffc, 0x2e1b21385c26c926, 0x4d2c6dfc5ac42aed,
    0x53380d139d95b3df, 0x650a73548baf63de, 0x766a0abb3c77b2a8, 0x81c2c92e47edaee6, 0x92722c851482353b,
    0xa2bfe8a14cf10364, 0xa81a664bbc423001, 0xc24b8b70d0f89791, 0xc76c51a30654be30, 0xd192e819d6ef5218,
    0xd69906245565a910, 0xf40e35855771202a, 0x106aa07032bbd1b8, 0x19a4c116b8d2d0c8, 0x1e376c085141ab53,
    0x2748774cdf8eeb99, 0x34b0bcb5e19b48a8, 0x391c0cb3c5c95a63, 0x4ed8aa4ae3418acb, 0x5b9cca4f7763e373,
    0x682e6ff3d6b2b8a3, 0x748f82ee5defb2fc, 0x78a5636f43172f60, 0x84c87814a1f0ab72, 0x8cc702081a6439ec,
    0x90befffa23631e28, 0xa4506cebde82bde9, 0xbef9a3f7b2c67915, 0xc67178f2e372532b, 0xca273eceea26619c,
    0xd186b8c721c0c207, 0xeada7dd6cde0eb1e, 0xf57d4f7fee6ed178, 0x06f067aa72176fba, 0x0a637dc5a2c898a6,
    0x113f9804bef90dae, 0x1b710b35131c471b, 0x28db77f523047d84, 0x32caab7b40c72493, 0x3c9ebe0a15c9bebc,
    0x431d67c49c100d4c, 0x4cc5d4becb3e42b6, 0x597f299cfc657e2a, 0x5fcb6fab3ad6faec, 0x6c44198c4a475817,
];

/// The most blocks any backend expands at once.
pub(crate) const MAX_LANES: usize = 8;

/// A vector of `N` 64-bit words, one per chain.
///
/// Methods are `inline(always)` so they end up inside the `target_feature`
/// functions below; calling them without that CPU feature is undefined behaviour.
trait Words: Copy {
    const N: usize;
    unsafe fn splat(x: u64) -> Self;
    unsafe fn gather(f: impl Fn(usize) -> u64) -> Self;
    unsafe fn add(self, o: Self) -> Self;
    unsafe fn xor(self, o: Self) -> Self;
    /// Rotate right by `R`; `L` must be `64 - R`.
    unsafe fn ror<const R: u32, const L: u32>(self) -> Self;
    unsafe fn shr<const R: u32>(self) -> Self;
    unsafe fn xor3(a: Self, b: Self, c: Self) -> Self;
    unsafe fn ch(e: Self, f: Self, g: Self) -> Self;
    unsafe fn maj(a: Self, b: Self, c: Self) -> Self;
    /// Write lane `l` of the eight words, big-endian, to `out + l * stride`.
    unsafe fn store(words: [Self; 8], out: *mut u8, stride: usize);
}

/// SHA-512 of a 64-byte message, message and digest both as native words.
#[inline(always)]
unsafe fn hash_digest<V: Words>(m: [V; 8]) -> [V; 8] {
    unsafe {
        let zero = V::splat(0);
        let mut w = [
            m[0],
            m[1],
            m[2],
            m[3],
            m[4],
            m[5],
            m[6],
            m[7],
            V::splat(1 << 63),
            zero,
            zero,
            zero,
            zero,
            zero,
            zero,
            V::splat(512),
        ];
        let mut s = IV.map(|x| V::splat(x));

        // Fully unrolled on purpose: the padding words are constants, and this
        // lets the compiler fold them out of the first expansion rounds.
        macro_rules! round {
            ($i:expr, $t:expr, $a:tt $b:tt $c:tt $d:tt $e:tt $f:tt $g:tt $h:tt) => {{
                let e = s[$e];
                let s1 = V::xor3(e.ror::<14, 50>(), e.ror::<18, 46>(), e.ror::<41, 23>());
                let t1 = s[$h].add(V::splat(K[$i + $t])).add(w[$t]).add(V::ch(e, s[$f], s[$g])).add(s1);
                let a = s[$a];
                let s0 = V::xor3(a.ror::<28, 36>(), a.ror::<34, 30>(), a.ror::<39, 25>());
                s[$d] = s[$d].add(t1);
                s[$h] = t1.add(s0).add(V::maj(a, s[$b], s[$c]));
            }};
        }
        macro_rules! rounds16 {
            ($i:expr) => {
                round!($i, 0, 0 1 2 3 4 5 6 7);  round!($i, 1, 7 0 1 2 3 4 5 6);
                round!($i, 2, 6 7 0 1 2 3 4 5);  round!($i, 3, 5 6 7 0 1 2 3 4);
                round!($i, 4, 4 5 6 7 0 1 2 3);  round!($i, 5, 3 4 5 6 7 0 1 2);
                round!($i, 6, 2 3 4 5 6 7 0 1);  round!($i, 7, 1 2 3 4 5 6 7 0);
                round!($i, 8, 0 1 2 3 4 5 6 7);  round!($i, 9, 7 0 1 2 3 4 5 6);
                round!($i, 10, 6 7 0 1 2 3 4 5); round!($i, 11, 5 6 7 0 1 2 3 4);
                round!($i, 12, 4 5 6 7 0 1 2 3); round!($i, 13, 3 4 5 6 7 0 1 2);
                round!($i, 14, 2 3 4 5 6 7 0 1); round!($i, 15, 1 2 3 4 5 6 7 0);
            };
        }
        macro_rules! expand {
            ($($t:literal)*) => {$({
                let (x, y) = (w[($t + 1) & 15], w[($t + 14) & 15]);
                let s0 = V::xor3(x.ror::<1, 63>(), x.ror::<8, 56>(), x.shr::<7>());
                let s1 = V::xor3(y.ror::<19, 45>(), y.ror::<61, 3>(), y.shr::<6>());
                w[$t] = w[$t].add(s0).add(w[($t + 9) & 15]).add(s1);
            })*};
        }
        rounds16!(0);
        expand!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15);
        rounds16!(16);
        expand!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15);
        rounds16!(32);
        expand!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15);
        rounds16!(48);
        expand!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15);
        rounds16!(64);

        for (x, iv) in s.iter_mut().zip(IV) {
            *x = x.add(V::splat(iv));
        }
        s
    }
}

/// Expand one starting digest per lane into one block of subkey per lane.
#[inline(always)]
unsafe fn expand_lanes<V: Words>(starts: &[[u64; 8]], out: *mut u8, stride: usize) {
    unsafe {
        assert!(starts.len() == V::N);
        let mut prev: [V; 8] = core::array::from_fn(|w| V::gather(|l| starts[l][w]));
        for i in 0..BLOCK_SIZE / 64 {
            let next = hash_digest(prev);
            let word = core::array::from_fn(|w| prev[w].xor(next[w]));
            V::store(word, out.add(i * 64), stride);
            prev = next;
        }
    }
}

impl Words for u64 {
    const N: usize = 1;
    #[inline(always)]
    unsafe fn splat(x: u64) -> Self {
        x
    }
    #[inline(always)]
    unsafe fn gather(f: impl Fn(usize) -> u64) -> Self {
        f(0)
    }
    #[inline(always)]
    unsafe fn add(self, o: Self) -> Self {
        self.wrapping_add(o)
    }
    #[inline(always)]
    unsafe fn xor(self, o: Self) -> Self {
        self ^ o
    }
    #[inline(always)]
    unsafe fn ror<const R: u32, const L: u32>(self) -> Self {
        self.rotate_right(R)
    }
    #[inline(always)]
    unsafe fn shr<const R: u32>(self) -> Self {
        self >> R
    }
    #[inline(always)]
    unsafe fn xor3(a: Self, b: Self, c: Self) -> Self {
        a ^ b ^ c
    }
    #[inline(always)]
    unsafe fn ch(e: Self, f: Self, g: Self) -> Self {
        g ^ (e & (f ^ g))
    }
    #[inline(always)]
    unsafe fn maj(a: Self, b: Self, c: Self) -> Self {
        (a & b) | (c & (a | b))
    }
    #[inline(always)]
    unsafe fn store(words: [Self; 8], out: *mut u8, _stride: usize) {
        for (i, w) in words.iter().enumerate() {
            unsafe { out.add(i * 8).cast::<[u8; 8]>().write(w.to_be_bytes()) }
        }
    }
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::{Words, expand_lanes};
    use core::arch::x86_64::*;

    #[derive(Clone, Copy)]
    struct X4(__m256i);
    #[derive(Clone, Copy)]
    struct X8(__m512i);

    impl Words for X4 {
        const N: usize = 4;
        #[inline(always)]
        unsafe fn splat(x: u64) -> Self {
            unsafe { X4(_mm256_set1_epi64x(x as i64)) }
        }
        #[inline(always)]
        unsafe fn gather(f: impl Fn(usize) -> u64) -> Self {
            unsafe { X4(core::mem::transmute::<[u64; 4], __m256i>(core::array::from_fn(f))) }
        }
        #[inline(always)]
        unsafe fn add(self, o: Self) -> Self {
            unsafe { X4(_mm256_add_epi64(self.0, o.0)) }
        }
        #[inline(always)]
        unsafe fn xor(self, o: Self) -> Self {
            unsafe { X4(_mm256_xor_si256(self.0, o.0)) }
        }
        #[inline(always)]
        unsafe fn ror<const R: u32, const L: u32>(self) -> Self {
            const { assert!(R + L == 64) };
            unsafe {
                X4(_mm256_or_si256(
                    _mm256_srl_epi64(self.0, _mm_cvtsi32_si128(R as i32)),
                    _mm256_sll_epi64(self.0, _mm_cvtsi32_si128(L as i32)),
                ))
            }
        }
        #[inline(always)]
        unsafe fn shr<const R: u32>(self) -> Self {
            unsafe { X4(_mm256_srl_epi64(self.0, _mm_cvtsi32_si128(R as i32))) }
        }
        #[inline(always)]
        unsafe fn xor3(a: Self, b: Self, c: Self) -> Self {
            unsafe { a.xor(b).xor(c) }
        }
        #[inline(always)]
        unsafe fn ch(e: Self, f: Self, g: Self) -> Self {
            unsafe { X4(_mm256_xor_si256(g.0, _mm256_and_si256(e.0, _mm256_xor_si256(f.0, g.0)))) }
        }
        #[inline(always)]
        unsafe fn maj(a: Self, b: Self, c: Self) -> Self {
            unsafe { X4(_mm256_or_si256(_mm256_and_si256(a.0, b.0), _mm256_and_si256(c.0, _mm256_or_si256(a.0, b.0)))) }
        }
        #[inline(always)]
        unsafe fn store(w: [Self; 8], out: *mut u8, stride: usize) {
            unsafe {
                let swap =
                    _mm256_broadcastsi128_si256(_mm_set_epi8(8, 9, 10, 11, 12, 13, 14, 15, 0, 1, 2, 3, 4, 5, 6, 7));
                for half in 0..2 {
                    let [a, b, c, d] = core::array::from_fn(|i| _mm256_shuffle_epi8(w[half * 4 + i].0, swap));
                    let (ab0, ab1) = (_mm256_unpacklo_epi64(a, b), _mm256_unpackhi_epi64(a, b));
                    let (cd0, cd1) = (_mm256_unpacklo_epi64(c, d), _mm256_unpackhi_epi64(c, d));
                    let rows = [
                        _mm256_permute2x128_si256::<0x20>(ab0, cd0),
                        _mm256_permute2x128_si256::<0x20>(ab1, cd1),
                        _mm256_permute2x128_si256::<0x31>(ab0, cd0),
                        _mm256_permute2x128_si256::<0x31>(ab1, cd1),
                    ];
                    for (l, r) in rows.into_iter().enumerate() {
                        _mm256_storeu_si256(out.add(l * stride + half * 32).cast(), r);
                    }
                }
            }
        }
    }

    impl Words for X8 {
        const N: usize = 8;
        #[inline(always)]
        unsafe fn splat(x: u64) -> Self {
            unsafe { X8(_mm512_set1_epi64(x as i64)) }
        }
        #[inline(always)]
        unsafe fn gather(f: impl Fn(usize) -> u64) -> Self {
            unsafe { X8(core::mem::transmute::<[u64; 8], __m512i>(core::array::from_fn(f))) }
        }
        #[inline(always)]
        unsafe fn add(self, o: Self) -> Self {
            unsafe { X8(_mm512_add_epi64(self.0, o.0)) }
        }
        #[inline(always)]
        unsafe fn xor(self, o: Self) -> Self {
            unsafe { X8(_mm512_xor_si512(self.0, o.0)) }
        }
        #[inline(always)]
        unsafe fn ror<const R: u32, const L: u32>(self) -> Self {
            unsafe { X8(_mm512_rorv_epi64(self.0, _mm512_set1_epi64(R as i64))) }
        }
        #[inline(always)]
        unsafe fn shr<const R: u32>(self) -> Self {
            unsafe { X8(_mm512_srli_epi64::<R>(self.0)) }
        }
        #[inline(always)]
        unsafe fn xor3(a: Self, b: Self, c: Self) -> Self {
            unsafe { X8(_mm512_ternarylogic_epi64::<0x96>(a.0, b.0, c.0)) }
        }
        #[inline(always)]
        unsafe fn ch(e: Self, f: Self, g: Self) -> Self {
            unsafe { X8(_mm512_ternarylogic_epi64::<0xCA>(e.0, f.0, g.0)) }
        }
        #[inline(always)]
        unsafe fn maj(a: Self, b: Self, c: Self) -> Self {
            unsafe { X8(_mm512_ternarylogic_epi64::<0xE8>(a.0, b.0, c.0)) }
        }
        #[inline(always)]
        unsafe fn store(w: [Self; 8], out: *mut u8, stride: usize) {
            unsafe {
                let swap = _mm512_broadcast_i32x4(_mm_set_epi8(8, 9, 10, 11, 12, 13, 14, 15, 0, 1, 2, 3, 4, 5, 6, 7));
                let w = w.map(|x| _mm512_shuffle_epi8(x.0, swap));
                // 8x8 transpose: pairs of words, then 128-bit quarters twice.
                let p: [__m512i; 8] = core::array::from_fn(|i| {
                    let (a, b) = (w[i & 6], w[i | 1]);
                    if i & 1 == 0 { _mm512_unpacklo_epi64(a, b) } else { _mm512_unpackhi_epi64(a, b) }
                });
                for odd in 0..2 {
                    let (p0, p2, p4, p6) = (p[odd], p[odd + 2], p[odd + 4], p[odd + 6]);
                    let lo0 = _mm512_shuffle_i64x2::<0x88>(p0, p2);
                    let hi0 = _mm512_shuffle_i64x2::<0xDD>(p0, p2);
                    let lo1 = _mm512_shuffle_i64x2::<0x88>(p4, p6);
                    let hi1 = _mm512_shuffle_i64x2::<0xDD>(p4, p6);
                    let rows = [
                        (odd, _mm512_shuffle_i64x2::<0x88>(lo0, lo1)),
                        (odd + 2, _mm512_shuffle_i64x2::<0x88>(hi0, hi1)),
                        (odd + 4, _mm512_shuffle_i64x2::<0xDD>(lo0, lo1)),
                        (odd + 6, _mm512_shuffle_i64x2::<0xDD>(hi0, hi1)),
                    ];
                    for (l, r) in rows {
                        _mm512_storeu_si512(out.add(l * stride).cast(), r);
                    }
                }
            }
        }
    }

    #[target_feature(enable = "avx2,bmi1,bmi2")]
    pub(super) unsafe fn expand_x4(starts: &[[u64; 8]], out: *mut u8, stride: usize) {
        unsafe { expand_lanes::<X4>(starts, out, stride) }
    }

    #[target_feature(enable = "avx512f,avx512bw")]
    pub(super) unsafe fn expand_x8(starts: &[[u64; 8]], out: *mut u8, stride: usize) {
        unsafe { expand_lanes::<X8>(starts, out, stride) }
    }

    #[target_feature(enable = "bmi1,bmi2")]
    pub(super) unsafe fn expand_x1(starts: &[[u64; 8]], out: *mut u8, stride: usize) {
        unsafe { expand_lanes::<u64>(starts, out, stride) }
    }
}

/// How many chains to run at once on this CPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Backend {
    Scalar,
    #[cfg(target_arch = "x86_64")]
    Avx2,
    #[cfg(target_arch = "x86_64")]
    Avx512,
}

impl Backend {
    pub(crate) fn available() -> Vec<Backend> {
        #[allow(unused_mut)]
        let mut found = vec![Backend::Scalar];
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("bmi1") && is_x86_feature_detected!("bmi2")
            {
                found.push(Backend::Avx2);
                if is_x86_feature_detected!("avx512f") && is_x86_feature_detected!("avx512bw") {
                    found.push(Backend::Avx512);
                }
            }
        }
        found
    }

    pub(crate) fn best() -> Backend {
        *Backend::available().last().unwrap()
    }

    pub(crate) fn lanes(self) -> usize {
        match self {
            Backend::Scalar => 1,
            #[cfg(target_arch = "x86_64")]
            Backend::Avx2 => 4,
            #[cfg(target_arch = "x86_64")]
            Backend::Avx512 => 8,
        }
    }

    /// Fill `out[l * stride..][..BLOCK_SIZE]` with the subkey grown from `starts[l]`.
    ///
    /// `out` needs room for [`Backend::lanes`] subkeys even when fewer are asked
    /// for; the spare slots are scratch.
    pub(crate) fn expand(self, starts: &[[u64; 8]], out: &mut [u8], stride: usize) {
        let lanes = self.lanes();
        assert!((1..=lanes).contains(&starts.len()));
        assert!(stride >= BLOCK_SIZE && out.len() >= (lanes - 1) * stride + BLOCK_SIZE);

        // A lone chain gains nothing from wide registers.
        let backend = if starts.len() == 1 { Backend::Scalar } else { self };
        let mut padded = [starts[0]; MAX_LANES];
        padded[..starts.len()].copy_from_slice(starts);
        let (starts, out) = (&padded[..backend.lanes()], out.as_mut_ptr());

        // SAFETY: the buffer size was checked above, and a wide backend only
        // exists if `available` saw its CPU features.
        unsafe {
            match backend {
                Backend::Scalar => {
                    #[cfg(target_arch = "x86_64")]
                    if is_x86_feature_detected!("bmi1") && is_x86_feature_detected!("bmi2") {
                        return x86::expand_x1(starts, out, stride);
                    }
                    expand_lanes::<u64>(starts, out, stride)
                }
                #[cfg(target_arch = "x86_64")]
                Backend::Avx2 => x86::expand_x4(starts, out, stride),
                #[cfg(target_arch = "x86_64")]
                Backend::Avx512 => x86::expand_x8(starts, out, stride),
            }
        }
    }
}
