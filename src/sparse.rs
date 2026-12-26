//! Store non-zero registers inline, then in an open-addressing hash table.
//!
//! A sketch starts sparse and becomes dense once this table would take more than half the
//! bytes of the dense register array, so a sketch of a few distinct values costs tens of bytes
//! instead of `2^P`. The table holds exactly the registers a dense sketch would hold, so both
//! representations give the same estimate and serialize to the same bytes.

/// Minimum table size, also used to preserve the low-precision dense cutoff.
const INITIAL_SLOTS: usize = 8;

// Seven packed registers plus the tag fit in 32 bytes on x86-64. Zero
// terminates the occupied prefix since every stored rank is positive.
const INLINE: usize = 7;

#[derive(Clone, Debug)]
pub(crate) enum SparseRegisters {
    Inline([u32; INLINE]),
    Table(Table),
}

impl Default for SparseRegisters {
    fn default() -> Self {
        Self::Inline([0; INLINE])
    }
}

impl SparseRegisters {
    fn slots(&self) -> &[u32] {
        match self {
            Self::Inline(a) => a,
            Self::Table(t) => &t.slots,
        }
    }

    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Inline(a) => a.iter().position(|&x| x == 0).unwrap_or(INLINE),
            Self::Table(t) => t.len,
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (usize, u8)> + '_ {
        self.slots()
            .iter()
            .filter(|&&v| v != 0)
            .map(|&v| ((v >> 8) as usize, v as u8))
    }

    #[inline(always)]
    pub(crate) fn set_max(&mut self, index: u32, rank: u8, max_slots: usize) -> bool {
        match self {
            Self::Table(t) => t.set_max(index, rank, max_slots),
            Self::Inline(_) => self.set_inline(index, rank, max_slots),
        }
    }

    // Keep the unrolled list scan out of the table update loop.
    #[inline(never)]
    fn set_inline(&mut self, index: u32, rank: u8, max_slots: usize) -> bool {
        let Self::Inline(entries) = self else {
            unreachable!()
        };
        let packed = index << 8 | u32::from(rank);
        for (i, slot) in entries.iter_mut().enumerate() {
            if *slot == 0 {
                if max_slots < INITIAL_SLOTS || (i + 1) * 4 > max_slots * 3 {
                    return false;
                }
                *slot = packed;
                return true;
            }
            if *slot >> 8 == index {
                *slot = (*slot).max(packed);
                return true;
            }
        }
        if !self.reserve(1, max_slots) {
            return false;
        }
        let Self::Table(t) = self else { unreachable!() };
        t.set_max(index, rank, max_slots)
    }

    pub(crate) fn reserve(&mut self, additional: usize, max_slots: usize) -> bool {
        if let Self::Table(t) = self {
            return t.reserve(additional, max_slots);
        }
        let needed = self.len() + additional;
        if needed == 0
            || (needed <= INLINE && max_slots >= INITIAL_SLOTS && needed * 4 <= max_slots * 3)
        {
            return true;
        }
        let mut t = Table::default();
        if !t.reserve(needed, max_slots) {
            return false;
        }
        for (i, r) in self.iter() {
            let pos = t.find(i as u32);
            t.slots[pos] = (i as u32) << 8 | u32::from(r);
            t.len += 1;
        }
        *self = Self::Table(t);
        true
    }
}

impl PartialEq for SparseRegisters {
    fn eq(&self, other: &Self) -> bool {
        if self.len() != other.len() {
            return false;
        }
        self.slots()
            .iter()
            .copied()
            .filter(|&x| x != 0)
            .all(|x| match other {
                Self::Inline(a) => a.contains(&x),
                Self::Table(t) => t.slots[t.find(x >> 8)] == x,
            })
    }
}
impl Eq for SparseRegisters {}

#[derive(Clone, Debug, Default)]
pub(crate) struct Table {
    /// Empty, or a power-of-two number of slots, at most 3/4 full. A free slot is 0, a used
    /// one is `index << 8 | rank` with `rank > 0`.
    slots: Box<[u32]>,
    len: usize,
}

impl Table {
    /// Raises register `index` to at least `rank`.
    ///
    /// Returns `false`, leaving the table unchanged, if that needs more than `max_slots`
    /// slots; the caller then switches to the dense representation.
    #[inline]
    pub(crate) fn set_max(&mut self, index: u32, rank: u8, max_slots: usize) -> bool {
        debug_assert!(rank > 0 && index < (1 << 24));
        if !self.slots.is_empty() {
            let pos = self.find(index);
            let slot = self.slots[pos];
            if slot != 0 {
                if rank > slot as u8 {
                    self.slots[pos] = index << 8 | rank as u32;
                }
                return true;
            }
            if (self.len + 1) * 4 <= self.slots.len() * 3 {
                self.slots[pos] = index << 8 | rank as u32;
                self.len += 1;
                return true;
            }
        }
        self.grow_and_insert(index, rank, max_slots)
    }

    /// Grows the table, if needed, to hold `additional` more registers without growing again.
    /// Returns `false`, leaving the table unchanged, if that needs more than `max_slots` slots.
    pub(crate) fn reserve(&mut self, additional: usize, max_slots: usize) -> bool {
        let needed = self.len + additional;
        if needed * 4 <= self.slots.len() * 3 {
            return true;
        }
        let slots = (needed * 4)
            .div_ceil(3)
            .next_power_of_two()
            .max(INITIAL_SLOTS);
        if slots > max_slots {
            return false;
        }
        self.rehash(slots);
        true
    }

    #[inline(never)]
    fn grow_and_insert(&mut self, index: u32, rank: u8, max_slots: usize) -> bool {
        let slots = (self.slots.len() * 2).max(INITIAL_SLOTS);
        if slots > max_slots {
            return false;
        }
        self.rehash(slots);
        let pos = self.find(index);
        self.slots[pos] = index << 8 | rank as u32;
        self.len += 1;
        true
    }

    fn rehash(&mut self, slots: usize) {
        let old = std::mem::replace(&mut self.slots, vec![0; slots].into_boxed_slice());
        for slot in old.iter().copied().filter(|slot| *slot != 0) {
            let pos = self.find(slot >> 8);
            self.slots[pos] = slot;
        }
    }

    /// The slot holding `index`, or the free slot where it belongs. `slots` must not be empty.
    #[inline]
    fn find(&self, index: u32) -> usize {
        let mask = self.slots.len() - 1;
        // Register indexes are already hash bits. An odd step visits every slot
        // in the power-of-two table, including when indexes share low bits.
        let step = (index as usize >> self.slots.len().trailing_zeros()) | 1;
        let mut pos = index as usize & mask;
        loop {
            let slot = self.slots[pos];
            if slot == 0 || slot >> 8 == index {
                return pos;
            }
            pos = (pos + step) & mask;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SparseRegisters;

    #[test]
    fn inline_promotion_preserves_ranks_and_low_precision_limit() {
        let mut s = SparseRegisters::default();
        for i in 0..6 {
            assert!(s.set_max(i, 1, 8));
        }
        assert!(!s.set_max(6, 1, 8));
        assert!(s.set_max(6, 1, 16));
        assert!(s.set_max(0, 5, 16));
        assert!(s.set_max(0, 2, 16));
        assert!(matches!(s, SparseRegisters::Inline(_)));
        let mut reserved = s.clone();
        assert!(reserved.reserve(1, 16));
        assert_eq!(reserved, s);
        assert_eq!(s, reserved);
        assert!(s.set_max(7, 3, 16));
        assert!(matches!(s, SparseRegisters::Table(_)));
        assert_eq!(s.len(), 8);
        assert!(s.iter().any(|r| r == (0, 5)));
    }

    #[test]
    fn equality_ignores_capacity_and_probe_order() {
        let mut a = SparseRegisters::default();
        let mut b = SparseRegisters::default();
        assert_eq!(a, b);
        assert!(b.reserve(40, 64));
        for i in 0..12 {
            assert!(a.set_max(i, 2, 64));
            assert!(b.set_max(11 - i, 2, 64));
        }
        assert_eq!(a, b);
        assert!(b.set_max(0, 3, 64));
        assert_ne!(a, b);
    }

    #[test]
    fn collisions_survive_growth_and_rank_updates() {
        // Same initial slot at every capacity; at 64 slots each adjacent
        // pair also shares a stride. Fill to the load limit, then revisit.
        let mut table = SparseRegisters::default();
        for i in 0..48 {
            assert!(table.set_max(i * 64, 1, 64));
        }
        for i in (0..48).rev() {
            assert!(table.set_max(i * 64, i as u8 + 1, 64));
            assert!(table.set_max(i * 64, 1, 64));
        }
        assert!(!table.set_max(48 * 64, 1, 64));
        let mut entries: Vec<_> = table.iter().collect();
        entries.sort_unstable();
        let expected: Vec<_> = (0..48).map(|i| (i * 64, i as u8 + 1)).collect();
        assert_eq!(entries, expected);
    }

    #[test]
    fn test_set_max_keeps_the_largest_rank() {
        let mut sparse = SparseRegisters::default();
        let mut expected = std::collections::BTreeMap::new();
        for i in 0..300u32 {
            let index = i.wrapping_mul(2_654_435_761) % 4096;
            let rank = (i % 7 + 1) as u8;
            assert!(sparse.set_max(index, rank, 1024));
            let e = expected.entry(index as usize).or_insert(0);
            *e = (*e).max(rank);
        }
        let mut got: Vec<_> = sparse.iter().collect();
        got.sort_unstable();
        assert_eq!(got, expected.into_iter().collect::<Vec<_>>());
        assert_eq!(sparse.len(), got.len());
    }

    #[test]
    fn test_set_max_refuses_to_outgrow_max_slots() {
        let mut sparse = SparseRegisters::default();
        // 16 slots hold 12 registers at 3/4 load.
        for index in 0..12 {
            assert!(sparse.set_max(index, 1, 16));
        }
        assert!(
            sparse.set_max(3, 5, 16),
            "updating a present register never grows"
        );
        assert!(!sparse.set_max(12, 1, 16));
        assert_eq!(sparse.len(), 12);
        assert!(!SparseRegisters::default().set_max(0, 1, 4));
    }

    #[test]
    fn test_reserve() {
        let mut sparse = SparseRegisters::default();
        assert!(sparse.reserve(0, 0), "nothing to add fits anywhere");
        assert!(sparse.set_max(7, 2, 64));
        assert!(sparse.reserve(40, 64));
        assert_eq!(sparse.slots().len(), 64);
        for index in 0..40 {
            assert!(sparse.set_max(100 + index, 1, 64));
        }
        assert_eq!(sparse.slots().len(), 64, "no growth after reserving");
        assert!(!sparse.reserve(48, 64));
        assert_eq!(sparse.len(), 41);
        assert!(sparse.iter().any(|r| r == (7, 2)));
    }
}
