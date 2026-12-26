//! # HyperLogLog
//!
//! `hyperloglog` port from [redis's implementation](https://github.com/redis/redis/blob/4930d19e70c391750479951022e207e19111eb55/src/hyperloglog.c)
//! Some codes are borrowed from:
//! 1. <https://github.com/crepererum/pdatastructs.rs/blob/3997ed50f6b6871c9e53c4c5e0f48f431405fc63/src/hyperloglog.rs>
//! 2. <https://github.com/apache/arrow-datafusion/blob/f203d863f5c8bc9f133f6dd9b2e34e57ac3cdddc/datafusion/physical-expr/src/aggregate/hyperloglog.rs>

use crate::sparse::SparseRegisters;
use crate::Hasher;
use core::hash::Hash;
use std::borrow::Cow;

/// By default, we use 2**14 registers like redis
pub const DEFAULT_P: usize = 14_usize;

/// Note: We don't make HyperLogLog as static struct by keeping `PhantomData<T>`
/// Callers should take care of its hash function to be unchanged.
/// P is the bucket number, must be [4, 18]
/// Q = 64 - P
/// Register num is 1 << P
///
/// A new sketch is sparse: it stores only its non-zero registers, and switches to a dense
/// `2^P`-byte register array once the sparse form would take more than half of that. Both
/// forms hold the same registers, so the representation never changes estimates, equality or
/// serialized bytes.
#[derive(Clone, Debug)]
pub struct HyperLogLog<const P: usize = DEFAULT_P> {
    repr: Repr,
}

#[derive(Clone, Debug)]
enum Repr {
    Sparse(SparseRegisters),
    /// Exactly `2^P` registers.
    Dense(Vec<u8>),
}

impl<const P: usize> Default for HyperLogLog<P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const P: usize> HyperLogLog<P> {
    /// note that this method should not be invoked in untrusted environment
    pub fn new() -> Self {
        assert!(
            (P >= 4) & (P <= 18),
            "P ({P}) must be larger or equal than 4 and smaller or equal than 18",
        );

        Self {
            repr: Repr::Sparse(SparseRegisters::default()),
        }
    }

    /// Builds a dense sketch from its `2^P` registers.
    pub fn with_registers(registers: Vec<u8>) -> Self {
        assert_eq!(registers.len(), Self::number_registers());

        Self {
            repr: Repr::Dense(registers),
        }
    }

    /// Adds an hash to the HyperLogLog.
    /// hash value is dertermined by caller
    #[inline]
    pub fn add_hash(&mut self, hash: u64) {
        let index = (hash & Self::register_mask()) as usize;
        let rank = (((hash >> P) | (1_u64 << Self::q())).trailing_zeros() + 1) as u8;
        self.set_max(index, rank);
    }

    /// Raises register `index` (`< 2^P`) to at least `rank` (`1..=Q + 1`).
    #[inline]
    pub(crate) fn set_max(&mut self, index: usize, rank: u8) {
        debug_assert!(index < Self::number_registers());
        debug_assert!(rank >= 1 && rank as usize <= Self::max_rank());
        match &mut self.repr {
            Repr::Dense(registers) => {
                // SAFETY: a dense sketch has `2^P` registers and `index < 2^P`.
                let val = unsafe { registers.get_unchecked_mut(index) };
                *val = (*val).max(rank);
            }
            Repr::Sparse(_) => self.set_max_sparse(index, rank),
        }
    }

    /// Out of line, so the dense path of [`set_max`](Self::set_max) stays small in loops.
    #[inline(never)]
    fn set_max_sparse(&mut self, index: usize, rank: u8) {
        if let Repr::Sparse(sparse) = &mut self.repr {
            if sparse.set_max(index as u32, rank, Self::max_sparse_slots()) {
                return;
            }
        }
        let registers = self.dense_registers_mut();
        registers[index] = registers[index].max(rank);
    }

    /// Before adding up to `additional` registers: grows a sparse table once to fit them, or
    /// switches to the dense representation now if they may not fit.
    #[inline]
    pub(crate) fn reserve_sparse(&mut self, additional: usize) {
        if let Repr::Sparse(sparse) = &mut self.repr {
            if !sparse.reserve(additional, Self::max_sparse_slots()) {
                self.densify();
            }
        }
    }

    /// Switches a sparse sketch to the dense representation.
    #[cold]
    fn densify(&mut self) {
        if let Repr::Sparse(sparse) = &self.repr {
            let mut registers = vec![0; Self::number_registers()];
            for (index, rank) in sparse.iter() {
                registers[index] = rank;
            }
            self.repr = Repr::Dense(registers);
        }
    }

    /// Dense registers for a bulk update, switching to the dense representation if needed.
    #[inline]
    pub(crate) fn dense_registers_mut(&mut self) -> &mut [u8] {
        if self.is_sparse() {
            self.densify();
        }
        match &mut self.repr {
            Repr::Dense(registers) => registers,
            Repr::Sparse(_) => unreachable!(),
        }
    }

    /// The non-zero registers as `(index, rank)`, in no particular order.
    pub(crate) fn for_each_register(&self, mut f: impl FnMut(usize, u8)) {
        match &self.repr {
            Repr::Dense(registers) => registers
                .iter()
                .enumerate()
                .filter(|(_, rank)| **rank != 0)
                .for_each(|(index, rank)| f(index, *rank)),
            Repr::Sparse(sparse) => sparse.iter().for_each(|(index, rank)| f(index, rank)),
        }
    }

    /// Whether the sketch stores only its non-zero registers.
    #[inline]
    pub fn is_sparse(&self) -> bool {
        matches!(self.repr, Repr::Sparse(_))
    }

    /// Adds an object to the HyperLogLog, hashed with [`FrozenAHash`](crate::FrozenAHash).
    ///
    /// Its hash follows the compiler channel, so it matches simple_hll 0.0.5 when that was built
    /// on the same channel with `ahash` 0.8.12 and default compiler flags.
    pub fn add_object<T: ?Sized + Hash>(&mut self, obj: &T) {
        self.add_object_by_hasher::<T, crate::FrozenAHash>(obj);
    }

    /// Adds an object to the HyperLogLog, hashed with `H`.
    #[inline]
    pub fn add_object_by_hasher<T: ?Sized + Hash, H: Hasher>(&mut self, obj: &T) {
        let hash = H::hll_hash(obj);
        self.add_hash(hash);
    }

    /// Merge equal precisions. Keeping `Self` here lets Rust infer the source precision.
    #[inline]
    pub fn merge(&mut self, other: &Self) {
        self.merge_from(other);
    }

    /// Merge a sketch of equal or higher precision.
    ///
    /// `other` may have a higher precision `Q >= P`: its registers are folded down to `2^P`,
    /// giving exactly the sketch of precision `P` that the same hashes would have built.
    /// A lower precision `Q < P` is rejected at compile time.
    ///
    /// ```
    /// use simple_hll::HyperLogLog;
    ///
    /// let mut fine = HyperLogLog::<16>::new();
    /// fine.add_object("a");
    /// let mut coarse = HyperLogLog::<14>::new();
    /// coarse.merge_from(&fine);
    /// assert_eq!(coarse.count(), 1);
    /// ```
    ///
    /// ```compile_fail
    /// use simple_hll::HyperLogLog;
    ///
    /// HyperLogLog::<16>::new().merge_from(&HyperLogLog::<14>::new());
    /// ```
    pub fn merge_from<const Q: usize>(&mut self, other: &HyperLogLog<Q>) {
        #[allow(clippy::let_unit_value)]
        let () = AssertFoldable::<P, Q>::OK;
        if Q == P {
            match &other.repr {
                Repr::Dense(registers) => {
                    merge_registers(self.dense_registers_mut(), registers);
                }
                Repr::Sparse(sparse) if matches!(&self.repr, Repr::Sparse(s) if s.len() == 0) => {
                    self.repr = Repr::Sparse(sparse.clone());
                }
                Repr::Sparse(sparse) => {
                    self.reserve_sparse(sparse.len());
                    for (index, rank) in sparse.iter() {
                        self.set_max(index, rank);
                    }
                }
            }
        } else {
            other.for_each_register(|index, rank| {
                let (index, rank) = fold_register::<P, Q>(index, rank);
                self.set_max(index, rank);
            });
        }
    }

    /// Counts registers by rank, including the implicit zeroes in a sparse sketch.
    #[inline]
    fn get_histogram(&self) -> [u32; 64] {
        let mut histogram = [0; 64];
        match &self.repr {
            Repr::Dense(registers) => {
                if P >= 10 {
                    return dense_histogram(registers);
                }
                for &r in registers {
                    histogram[r as usize] += 1;
                }
            }
            Repr::Sparse(sparse) => {
                histogram[0] = (Self::number_registers() - sparse.len()) as u32;
                for (_, r) in sparse.iter() {
                    histogram[r as usize] += 1;
                }
            }
        }
        histogram
    }

    /// Guess the number of unique elements seen by the HyperLogLog.
    #[inline]
    pub fn count(&self) -> usize {
        self.estimate().round() as usize
    }

    /// The unrounded estimate of [`count`](Self::count).
    pub fn estimate(&self) -> f64 {
        let m = Self::number_registers() as f64;
        let q = Self::q();
        if let Repr::Sparse(s) = &self.repr {
            let len = s.len();
            if len <= 32 {
                // With no saturated ranks, tau is zero. Sum 2^-rank in units
                // of 2^-46; even 32 rank-one terms fit exactly in an f64.
                let mut sum = 0u64;
                let mut largest = 0;
                for (_, rank) in s.iter() {
                    largest = largest.max(rank);
                    sum += (1u64 << 46) >> rank;
                }
                if largest <= 46 && largest as usize <= q {
                    let z = sum as f64 / (1u64 << 46) as f64 + small_sigma::<P>(len);
                    return 0.5 / 2_f64.ln() * m * m / z;
                }
            }
        }
        let histogram = self.get_histogram();
        let mut z = m * hll_tau((m - histogram[q + 1] as f64) / m);
        for i in histogram[1..=q].iter().rev() {
            z += *i as f64;
            z *= 0.5;
        }
        z += m * hll_sigma(histogram[0] as f64 / m);

        0.5 / 2_f64.ln() * m * m / z
    }

    /// Ertl's maximum likelihood estimate of the cardinality, including after a merge.
    ///
    /// This is an opt-in alternative to [`estimate`](Self::estimate), which remains the
    /// improved raw estimator used by [`count`](Self::count) and the error bounds.
    /// It returns zero for an empty sketch and infinity when all registers are saturated.
    ///
    /// # Panics
    /// Panics if the sketch contains a rank outside the valid range for `P`.
    pub fn estimate_mle(&self) -> f64 {
        let histogram = self.get_histogram();
        assert!(histogram[Self::max_rank() + 1..]
            .iter()
            .all(|&count| count == 0));
        crate::mle::estimate(&histogram, Self::number_registers() as u32, Self::q())
    }

    /// Lower bound of the number of unique elements, `num_std_dev` standard errors
    /// ([`error_rate`](Self::error_rate)) below the estimate: 1, 2 and 3 cover about 68%, 95%
    /// and 99.7% of cases. Never below the number of non-zero registers, which is a hard
    /// lower bound when hashes do not collide.
    pub fn lower_bound(&self, num_std_dev: f64) -> f64 {
        let eps = num_std_dev * Self::error_rate();
        (self.estimate() / (1.0 + eps)).max(self.num_nonzero_registers() as f64)
    }

    /// Upper bound of the number of unique elements, `num_std_dev` standard errors
    /// ([`error_rate`](Self::error_rate)) above the estimate; see
    /// [`lower_bound`](Self::lower_bound).
    pub fn upper_bound(&self, num_std_dev: f64) -> f64 {
        let eps = num_std_dev * Self::error_rate();
        let upper = if eps < 1.0 {
            self.estimate() / (1.0 - eps)
        } else {
            f64::INFINITY
        };
        upper.max(self.num_nonzero_registers() as f64)
    }

    #[inline]
    fn q() -> usize {
        64 - P
    }

    /// Largest register value, `Q + 1`.
    #[inline]
    pub(crate) fn max_rank() -> usize {
        Self::q() + 1
    }

    /// Most slots of the sparse representation: 4 bytes each, half the dense size.
    #[inline]
    fn max_sparse_slots() -> usize {
        Self::number_registers() / 8
    }

    #[inline]
    fn register_mask() -> u64 {
        Self::number_registers() as u64 - 1
    }

    #[inline]
    pub fn number_registers() -> usize {
        1 << P
    }

    #[inline]
    pub fn error_rate() -> f64 {
        1.04f64 / (Self::number_registers() as f64).sqrt()
    }

    #[inline]
    pub fn max_byte_size() -> usize {
        Self::number_registers()
    }

    #[inline]
    pub fn num_empty_registers(&self) -> usize {
        Self::number_registers() - self.num_nonzero_registers()
    }

    #[inline]
    pub(crate) fn num_nonzero_registers(&self) -> usize {
        match &self.repr {
            Repr::Dense(registers) => registers
                .chunks(128)
                .map(|chunk| {
                    // At most 128 ones: byte sums cannot overflow, and LLVM can
                    // reduce many lanes before widening to the final count.
                    chunk.iter().map(|&r| u8::from(r != 0)).sum::<u8>() as usize
                })
                .sum(),
            Repr::Sparse(sparse) => sparse.len(),
        }
    }

    /// All `2^P` registers; a sparse sketch expands them into a new array.
    #[inline]
    pub fn get_registers(&self) -> Cow<'_, [u8]> {
        match &self.repr {
            Repr::Dense(registers) => Cow::Borrowed(registers),
            Repr::Sparse(sparse) => {
                let mut registers = vec![0; Self::number_registers()];
                for (index, rank) in sparse.iter() {
                    registers[index] = rank;
                }
                Cow::Owned(registers)
            }
        }
    }
}

impl<const P: usize> PartialEq for HyperLogLog<P> {
    /// Sketches are equal when their registers are, whatever their representation.
    fn eq(&self, other: &Self) -> bool {
        match (&self.repr, &other.repr) {
            (Repr::Dense(a), Repr::Dense(b)) => a == b,
            (Repr::Sparse(a), Repr::Sparse(b)) => a == b,
            (Repr::Dense(d), Repr::Sparse(s)) | (Repr::Sparse(s), Repr::Dense(d)) => {
                s.iter().all(|(i, r)| d[i] == r) && d.iter().filter(|&&r| r != 0).count() == s.len()
            }
        }
    }
}

impl<const P: usize> Eq for HyperLogLog<P> {}

/// Fails to compile when a sketch of precision `Q` is merged into one of a higher precision `P`.
struct AssertFoldable<const P: usize, const Q: usize>;

impl<const P: usize, const Q: usize> AssertFoldable<P, Q> {
    const OK: () = assert!(Q >= P, "cannot merge a lower-precision HyperLogLog");
}

/// Maps register `index` of rank `rank` of a precision-`Q` sketch to the register of a
/// precision-`P` sketch (`P <= Q`) that the same hashes would have set.
///
/// The precision-`P` register index is the low `P` bits of the hash, and its rank counts the
/// trailing zeros after them, which start with the `Q - P` high bits of the precision-`Q` index.
#[inline]
fn fold_register<const P: usize, const Q: usize>(index: usize, rank: u8) -> (usize, u8) {
    let high = index >> P;
    if high != 0 {
        (index & ((1 << P) - 1), high.trailing_zeros() as u8 + 1)
    } else {
        (index, rank + (Q - P) as u8)
    }
}

/// Register-wise max of `src` into `dst`. Returns the largest value in `src`, so callers can
/// validate untrusted registers without a second pass.
///
/// Uses explicit 128-bit SIMD (SSE2 on x86_64, NEON on aarch64, both baseline features)
/// instead of relying on loop auto-vectorization, which is disabled when the caller is built
/// with `opt-level = "s"`/`"z"` (and, under LTO, a per-crate `opt-level` override does not
/// bring it back). The scalar loop is about 20x slower in that setting.
pub(crate) fn merge_registers(dst: &mut [u8], src: &[u8]) -> u8 {
    debug_assert_eq!(dst.len(), src.len(), "register counts differ");
    let len = dst.len().min(src.len());
    let (dst, src) = (&mut dst[..len], &src[..len]);
    let simd_len = len - len % 16;
    let mut max = merge_chunks_16(&mut dst[..simd_len], &src[..simd_len]);
    for (d, s) in dst[simd_len..].iter_mut().zip(&src[simd_len..]) {
        *d = (*d).max(*s);
        max = max.max(*s);
    }
    max
}

/// [`merge_registers`] for lengths that are a multiple of 16.
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
// `chunks_exact` instead of `as_chunks` keeps this building on Rust < 1.88.
#[allow(clippy::chunks_exact_to_as_chunks)]
#[inline(always)]
fn merge_chunks_16(dst: &mut [u8], src: &[u8]) -> u8 {
    use core::arch::x86_64::{_mm_loadu_si128, _mm_max_epu8, _mm_setzero_si128, _mm_storeu_si128};
    let mut lanes = [0u8; 16];
    // SAFETY: SSE2 is enabled (cfg above); every chunk addresses 16 readable/writable bytes,
    // and the loads/stores are unaligned.
    unsafe {
        let mut acc = _mm_setzero_si128();
        for (d, s) in dst.chunks_exact_mut(16).zip(src.chunks_exact(16)) {
            let s = _mm_loadu_si128(s.as_ptr().cast());
            acc = _mm_max_epu8(acc, s);
            let max = _mm_max_epu8(_mm_loadu_si128(d.as_ptr().cast()), s);
            _mm_storeu_si128(d.as_mut_ptr().cast(), max);
        }
        _mm_storeu_si128(lanes.as_mut_ptr().cast(), acc);
    }
    lanes.into_iter().fold(0, u8::max)
}

/// [`merge_registers`] for lengths that are a multiple of 16.
#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[allow(clippy::chunks_exact_to_as_chunks)]
#[inline(always)]
fn merge_chunks_16(dst: &mut [u8], src: &[u8]) -> u8 {
    use core::arch::aarch64::{vdupq_n_u8, vld1q_u8, vmaxq_u8, vmaxvq_u8, vst1q_u8};
    // SAFETY: NEON is enabled (cfg above); every chunk addresses 16 readable/writable bytes.
    unsafe {
        let mut acc = vdupq_n_u8(0);
        for (d, s) in dst.chunks_exact_mut(16).zip(src.chunks_exact(16)) {
            let s = vld1q_u8(s.as_ptr());
            acc = vmaxq_u8(acc, s);
            vst1q_u8(d.as_mut_ptr(), vmaxq_u8(vld1q_u8(d.as_ptr()), s));
        }
        vmaxvq_u8(acc)
    }
}

/// [`merge_registers`] for lengths that are a multiple of 16.
#[cfg(not(any(
    all(target_arch = "x86_64", target_feature = "sse2"),
    all(target_arch = "aarch64", target_feature = "neon")
)))]
#[inline(always)]
fn merge_chunks_16(dst: &mut [u8], src: &[u8]) -> u8 {
    let mut max = 0;
    for (d, s) in dst.iter_mut().zip(src) {
        *d = (*d).max(*s);
        max = max.max(*s);
    }
    max
}

// For small sketches the correction depends only on precision and occupancy.
// Evaluate it with the same arithmetic as the histogram path, once per pair.
fn small_sigma<const P: usize>(len: usize) -> f64 {
    use std::sync::OnceLock;
    static CACHE: [[OnceLock<f64>; 33]; 15] = [const { [const { OnceLock::new() }; 33] }; 15];
    *CACHE[P - 4][len].get_or_init(|| {
        let m = (1usize << P) as f64;
        m * hll_sigma((m - len as f64) / m)
    })
}

/// Four independent counters per rank avoid a dependency chain when adjacent
/// registers have the same rank. Keep their stack space out of the sparse path.
#[inline(never)]
fn dense_histogram(registers: &[u8]) -> [u32; 64] {
    let mut a = [0; 64];
    let mut b = [0; 64];
    let mut c = [0; 64];
    let mut d = [0; 64];
    // Every dense sketch has 2^P registers, with P >= 4.
    debug_assert_eq!(registers.len() % 4, 0);
    for chunk in registers.chunks_exact(4) {
        a[chunk[0] as usize] += 1;
        b[chunk[1] as usize] += 1;
        c[chunk[2] as usize] += 1;
        d[chunk[3] as usize] += 1;
    }
    for i in 0..64 {
        a[i] += b[i] + c[i] + d[i];
    }
    a
}

/// Helper function sigma as defined in
/// "New cardinality estimation algorithms for HyperLogLog sketches"
/// Otmar Ertl, https://arxiv.org/abs/1702.01284
#[inline]
fn hll_sigma(x: f64) -> f64 {
    if x == 1. {
        f64::INFINITY
    } else {
        let mut y = 1.0;
        let mut z = x;
        let mut x = x;
        loop {
            x *= x;
            let z_prime = z;
            z += x * y;
            y += y;

            if z_prime == z {
                break;
            }
        }
        z
    }
}

/// Helper function tau as defined in
/// "New cardinality estimation algorithms for HyperLogLog sketches"
/// Otmar Ertl, https://arxiv.org/abs/1702.01284
#[inline]
fn hll_tau(x: f64) -> f64 {
    if x == 0.0 || x == 1.0 {
        0.0
    } else {
        let mut y = 1.0;
        let mut z = 1.0 - x;
        let mut x = x;
        loop {
            x = x.sqrt();
            let z_prime = z;
            y *= 0.5;
            z -= (1.0 - x).powi(2) * y;
            if z_prime == z {
                break;
            }
        }
        z / 3.0
    }
}

#[cfg(test)]
mod tests {
    use crate::HyperLogLog;

    const P: usize = 14;
    const NUM_REGISTERS: usize = 1 << P;

    fn compare_with_delta(got: usize, expected: usize) {
        let expected = expected as f64;
        let diff = (got as f64) - expected;
        let diff = diff.abs() / expected;
        // times 6 because we want the tests to be stable
        // so we allow a rather large margin of error
        // this is adopted from redis's unit test version as well
        let margin = 1.04 / ((NUM_REGISTERS as f64).sqrt()) * 6.0;
        assert!(
            diff <= margin,
            "{} is not near {} percent of {} which is ({}, {})",
            got,
            margin,
            expected,
            expected * (1.0 - margin),
            expected * (1.0 + margin)
        );
    }

    macro_rules! sized_number_test {
        ($SIZE: expr, $T: tt) => {{
            let mut hll = HyperLogLog::<P>::new();
            for i in 0..$SIZE {
                hll.add_object(&(i as $T));
            }
            compare_with_delta(hll.count(), $SIZE);
        }};
    }

    macro_rules! typed_large_number_test {
        ($SIZE: expr) => {{
            sized_number_test!($SIZE, u64);
            sized_number_test!($SIZE, u128);
            sized_number_test!($SIZE, i64);
            sized_number_test!($SIZE, i128);
        }};
    }

    macro_rules! typed_number_test {
        ($SIZE: expr) => {{
            sized_number_test!($SIZE, u16);
            sized_number_test!($SIZE, u32);
            sized_number_test!($SIZE, i16);
            sized_number_test!($SIZE, i32);
            typed_large_number_test!($SIZE);
        }};
    }

    #[test]
    fn test_empty() {
        let hll = HyperLogLog::<P>::new();
        assert_eq!(hll.count(), 0);
    }

    #[test]
    fn test_one() {
        let mut hll = HyperLogLog::<P>::new();
        hll.add_hash(1);
        assert_eq!(hll.count(), 1);
    }

    #[test]
    fn test_number_100() {
        typed_number_test!(100);
    }

    #[test]
    fn test_number_1k() {
        typed_number_test!(1_000);
    }

    #[test]
    fn test_number_10k() {
        typed_number_test!(10_000);
    }

    #[test]
    fn test_number_100k() {
        typed_large_number_test!(100_000);
    }

    #[test]
    fn test_number_1m() {
        typed_large_number_test!(1_000_000);
    }

    #[test]
    fn test_empty_merge() {
        let mut hll = HyperLogLog::<P>::new();
        hll.merge(&HyperLogLog::new());
        assert_eq!(hll.count(), 0);
    }

    #[test]
    fn dense_occupancy_counts_full_and_partial_chunks() {
        fn check<const P: usize>() {
            let m = 1usize << P;
            for n in [0, 1, 127, 128, 129, m / 3, m / 3 + 1, m - 1, m] {
                let mut registers = vec![0; m];
                for i in 0..n.min(m) {
                    registers[(i * 53) % m] = (i % 40 + 1) as u8;
                }
                let h = HyperLogLog::<P>::with_registers(registers);
                assert_eq!(h.num_empty_registers(), m - n.min(m));
            }
        }
        check::<4>();
        check::<7>();
        check::<14>();
        check::<18>();
    }

    #[test]
    fn test_merge_registers_matches_scalar_max() {
        // All byte values, unaligned starts, and lengths that are not multiples of 16.
        let src: Vec<u8> = (0..1024u32)
            .map(|i| (i.wrapping_mul(2654435761) >> 24) as u8)
            .collect();
        let dst: Vec<u8> = (0..1024u32)
            .map(|i| (i.wrapping_mul(40503) >> 8) as u8)
            .collect();
        for (offset, len) in [(0, 0), (0, 15), (0, 16), (1, 33), (3, 1000), (0, 1024)] {
            let mut got = dst[offset..offset + len].to_vec();
            let max = crate::hyperloglog::merge_registers(&mut got, &src[..len]);
            assert_eq!(max, src[..len].iter().copied().max().unwrap_or(0));
            let expected: Vec<u8> = dst[offset..offset + len]
                .iter()
                .zip(&src[..len])
                .map(|(d, s)| (*d).max(*s))
                .collect();
            assert_eq!(got, expected, "offset = {offset}, len = {len}");
        }
    }

    #[test]
    fn test_merge_overlapped() {
        let mut hll = HyperLogLog::<P>::new();
        for i in 0..1000 {
            hll.add_object(&i);
        }

        let other = HyperLogLog::<P>::new();
        for i in 0..1000 {
            hll.add_object(&i);
        }

        hll.merge(&other);
        compare_with_delta(hll.count(), 1000);
    }

    #[test]
    fn test_repetition() {
        let mut hll = HyperLogLog::<P>::new();
        for i in 0..1_000_000 {
            hll.add_object(&(i % 1000));
        }
        compare_with_delta(hll.count(), 1000);
    }

    macro_rules! custom_hasher_test {
        ($SIZE: expr, $H: ty, $T: tt) => {{
            let mut hll = HyperLogLog::<P>::new();
            for i in 0..$SIZE {
                hll.add_object_by_hasher::<$T, $H>(&(i as $T));
            }
            compare_with_delta(hll.count(), $SIZE);
        }};
    }

    #[test]
    fn test_xxhash_hll() {
        use core::hash::{BuildHasher, Hash};
        #[derive(Default)]
        struct XXH3;
        impl crate::Hasher for XXH3 {
            fn hll_hash<T: Hash>(x: T) -> u64 {
                let builder = xxhash_rust::xxh3::Xxh3Builder::default();
                builder.hash_one(x)
            }
        }

        #[derive(Default)]
        struct XXH3WithSeed;
        const SEED: u64 = 0x1234_5678_u64;

        impl crate::Hasher for XXH3WithSeed {
            fn hll_hash<T: Hash>(x: T) -> u64 {
                let builder = xxhash_rust::xxh3::Xxh3Builder::default().with_seed(SEED);
                builder.hash_one(x)
            }
        }

        custom_hasher_test!(1000, XXH3, u16);
        custom_hasher_test!(1000, XXH3, i32);
        custom_hasher_test!(1000, XXH3, i64);

        custom_hasher_test!(1000, XXH3WithSeed, u16);
        custom_hasher_test!(1000, XXH3WithSeed, i32);
        custom_hasher_test!(1000, XXH3WithSeed, i64);
    }

    /// Deterministic, well-mixed 64-bit hashes (SplitMix64).
    fn hashes(seed: u64, n: usize) -> impl Iterator<Item = u64> {
        (0..n as u64).map(move |i| {
            let mut z = seed
                .wrapping_add(i.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15))
                .wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        })
    }

    fn sketch<const Q: usize>(seed: u64, n: usize) -> HyperLogLog<Q> {
        let mut hll = HyperLogLog::<Q>::new();
        hashes(seed, n).for_each(|h| hll.add_hash(h));
        hll
    }

    /// The same hashes added to a sketch that is dense from the start.
    fn dense_sketch<const Q: usize>(seed: u64, n: usize) -> HyperLogLog<Q> {
        let mut hll = HyperLogLog::<Q>::with_registers(vec![0; 1 << Q]);
        hashes(seed, n).for_each(|h| hll.add_hash(h));
        hll
    }

    fn check_sparse_matches_dense<const Q: usize>() {
        for n in [0, 1, 10, 100, 500, 1_000, 2_000, 5_000, 50_000] {
            let sparse = sketch::<Q>(7, n);
            let dense = dense_sketch::<Q>(7, n);
            assert!(!dense.is_sparse());
            assert_eq!(sparse.get_registers(), dense.get_registers(), "P={Q} n={n}");
            assert_eq!(sparse.estimate(), dense.estimate(), "P={Q} n={n}");
            assert_eq!(sparse.estimate_mle(), dense.estimate_mle(), "P={Q} n={n}");
            assert_eq!(sparse.num_empty_registers(), dense.num_empty_registers());
            assert!(sparse == dense, "P={Q} n={n}");
            assert!(dense == sparse, "P={Q} n={n}");
        }
    }

    #[test]
    fn test_mle_known_likelihoods() {
        const M: usize = 1 << 14;
        type Sketch = HyperLogLog<14>;

        assert_eq!(Sketch::new().estimate_mle(), 0.0);
        assert_eq!(
            Sketch::with_registers(vec![51; M]).estimate_mle(),
            f64::INFINITY
        );
        // If every rank is k (1 <= k <= q), its probability is maximized at
        // x / 2^k = ln(2), where x is the cardinality per register.
        for rank in [1, 5, 50] {
            let estimated = Sketch::with_registers(vec![rank; M]).estimate_mle();
            let expected = M as f64 * (1u64 << rank) as f64 * 2_f64.ln();
            assert!(
                (estimated / expected - 1.0).abs() < 1e-8,
                "rank={rank}: {estimated} vs {expected}"
            );
        }
    }

    #[test]
    fn test_mle_near_saturation() {
        const M: usize = 1 << 12;
        const Q: u8 = 64 - 12;
        let mut registers = vec![Q + 1; M];
        registers[0] = Q;
        let hll = HyperLogLog::<12>::with_registers(registers);
        // With one rank-q register and all other registers saturated, the
        // score is zero at cardinality / 2^64 = ln(m + 1).
        let expected = 2_f64.powi(64) * (M as f64).ln_1p();
        assert!((hll.estimate_mle() / expected - 1.0).abs() < 1e-8);
    }

    #[test]
    fn test_mle_mixed_ranks() {
        let registers = [0, 1, 1, 2, 3, 3, 8, 10, 10, 10, 10, 12, 60, 61, 61, 61];
        let hll = HyperLogLog::<4>::with_registers(registers.to_vec());
        // Evaluate the score in (39) directly (one exponential per rank) at
        // the returned root; this does not use the recurrence or stopping rule.
        let x = hll.estimate_mle() / registers.len() as f64;
        let score: f64 = registers
            .into_iter()
            .map(|r| {
                let arg = x / (1u64 << r.min(60)) as f64;
                let tail = if r == 0 { 0.0 } else { arg / arg.exp_m1() };
                tail - if r <= 60 { arg } else { 0.0 }
            })
            .sum();
        assert!(score.abs() < 1e-7, "score={score}");
    }

    #[test]
    fn cached_sigma_matches_histogram_correction() {
        fn check<const P: usize>() {
            let m = 1usize << P;
            for len in 0..=32.min(m) {
                let expected = m as f64 * super::hll_sigma((m - len) as f64 / m as f64);
                assert_eq!(super::small_sigma::<P>(len).to_bits(), expected.to_bits());
            }
        }
        macro_rules! check_all {
            ($($p:literal),*) => { $(check::<$p>();)* };
        }
        check_all!(4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18);
    }

    #[test]
    fn small_estimate_matches_histogram_at_cutoffs() {
        for n in [1, 6, 7, 8, 31, 32, 33] {
            for rank in [1, 46, 47, 50, 51] {
                let mut s = HyperLogLog::<14>::new();
                for i in 0..n {
                    s.set_max(i, if i == 0 { rank } else { 1 });
                }
                let dense = HyperLogLog::<14>::with_registers(s.get_registers().into_owned());
                assert_eq!(s.estimate().to_bits(), dense.estimate().to_bits());
            }
        }
        // At P18 the saturated rank is 47.
        let mut s = HyperLogLog::<18>::new();
        s.add_hash(0);
        let dense = HyperLogLog::<18>::with_registers(s.get_registers().into_owned());
        assert_eq!(s.estimate().to_bits(), dense.estimate().to_bits());
    }

    #[test]
    fn test_sparse_matches_dense() {
        check_sparse_matches_dense::<4>();
        check_sparse_matches_dense::<8>();
        check_sparse_matches_dense::<12>();
        check_sparse_matches_dense::<14>();
        check_sparse_matches_dense::<18>();
    }

    #[test]
    fn test_sparse_until_half_the_dense_size() {
        assert!(HyperLogLog::<P>::new().is_sparse());
        // 2^14 / 8 slots at 3/4 load.
        assert!(sketch::<P>(1, 1_000).is_sparse());
        assert!(!sketch::<P>(1, 3_000).is_sparse());
        // Too few registers to be worth a table.
        assert!(!sketch::<4>(1, 1).is_sparse());
    }

    #[test]
    fn test_merge_any_representation() {
        for (a, b) in [(0, 0), (10, 20), (20, 5_000), (5_000, 20), (5_000, 50_000)] {
            let mut expected = dense_sketch::<P>(1, a);
            expected.merge(&dense_sketch::<P>(2, b));
            for (left, right) in [
                (sketch::<P>(1, a), sketch::<P>(2, b)),
                (sketch::<P>(1, a), dense_sketch::<P>(2, b)),
                (dense_sketch::<P>(1, a), sketch::<P>(2, b)),
            ] {
                let mut got = left;
                got.merge(&right);
                assert!(got == expected, "a={a} b={b}");
                assert_eq!(got.count(), expected.count());
                assert_eq!(got.estimate_mle(), expected.estimate_mle());
            }
        }
    }

    fn check_fold<const LOW: usize, const HIGH: usize>() {
        for n in [0, 1, 100, 3_000, 200_000] {
            let expected = sketch::<LOW>(3, n);
            for high in [sketch::<HIGH>(3, n), dense_sketch::<HIGH>(3, n)] {
                let mut got = HyperLogLog::<LOW>::new();
                got.merge_from(&high);
                assert!(got == expected, "{HIGH} -> {LOW}, n={n}");
            }
        }
    }

    #[test]
    fn test_merge_folds_higher_precision() {
        check_fold::<4, 14>();
        check_fold::<12, 14>();
        check_fold::<14, 16>();
        check_fold::<14, 18>();
        check_fold::<17, 18>();
    }

    #[test]
    fn test_bounds() {
        let empty = HyperLogLog::<P>::new();
        assert_eq!((empty.lower_bound(2.0), empty.upper_bound(2.0)), (0.0, 0.0));

        // 2 standard errors cover about 95% of sketches.
        const TRIALS: u64 = 400;
        for n in [100, 5_000, 100_000] {
            let mut covered = 0;
            for seed in 0..TRIALS {
                let hll = sketch::<10>(seed << 32, n);
                let (lower, upper) = (hll.lower_bound(2.0), hll.upper_bound(2.0));
                assert!(lower <= hll.estimate() && hll.estimate() <= upper);
                assert!(lower >= (1024 - hll.num_empty_registers()) as f64);
                covered += (lower <= n as f64 && n as f64 <= upper) as u64;
            }
            assert!(covered * 100 >= TRIALS * 90, "n={n}: {covered}/{TRIALS}");
        }
    }
}
