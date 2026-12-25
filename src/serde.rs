use crate::HyperLogLog;
use std::borrow::Cow;

/// Serialized form. Variants keep their order: Borsh encodes the variant index.
#[derive(serde::Serialize, borsh::BorshSerialize)]
enum HyperLogLogVariantRef<'a> {
    Empty,
    /// Non-zero registers by index, for `P <= 16`.
    Sparse {
        data: Vec<(u16, u8)>,
    },
    /// Encoded like `Vec<u8>`.
    Full(Cow<'a, [u8]>),
    /// Non-zero registers by index, for `P > 16`, whose indexes do not fit in `u16`.
    SparseWide {
        data: Vec<(u32, u8)>,
    },
}

#[derive(serde::Deserialize, borsh::BorshDeserialize)]
enum HyperLogLogVariant {
    Empty,
    Sparse { data: Vec<(u16, u8)> },
    Full(Vec<u8>),
    SparseWide { data: Vec<(u32, u8)> },
}

impl<const P: usize> TryFrom<HyperLogLogVariant> for HyperLogLog<P> {
    type Error = String;

    fn try_from(value: HyperLogLogVariant) -> Result<Self, String> {
        if let HyperLogLogVariant::Full(registers) = value {
            check_full::<P>(&registers)?;
            check_value::<P>(registers.iter().copied().max().unwrap_or(0))?;
            return Ok(HyperLogLog::<P>::with_registers(registers));
        }
        let mut hll = HyperLogLog::<P>::new();
        hll.merge_variant(value)?;
        Ok(hll)
    }
}

impl<'a, const P: usize> From<&'a HyperLogLog<P>> for HyperLogLogVariantRef<'a> {
    fn from(hll: &'a HyperLogLog<P>) -> Self {
        let len = hll.num_nonzero_registers();
        // Keep the existing wire threshold and index order, independent of storage.
        if len == 0 {
            Self::Empty
        } else if len * 3 > HyperLogLog::<P>::number_registers() {
            Self::Full(hll.get_registers())
        } else if P <= 16 {
            Self::Sparse {
                data: hll.sorted_entries(len, |i| i as u16),
            }
        } else {
            Self::SparseWide {
                data: hll.sorted_entries(len, |i| i as u32),
            }
        }
    }
}

impl<const P: usize> serde::Serialize for HyperLogLog<P> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let v: HyperLogLogVariantRef<'_> = self.into();
        v.serialize(serializer)
    }
}

impl<'de, const P: usize> serde::Deserialize<'de> for HyperLogLog<P> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let v = HyperLogLogVariant::deserialize(deserializer)?;
        v.try_into().map_err(serde::de::Error::custom)
    }
}

impl<const P: usize> borsh::BorshSerialize for HyperLogLog<P> {
    fn serialize<W: std::io::prelude::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        let v: HyperLogLogVariantRef<'_> = self.into();
        v.serialize(writer)
    }
}

impl<const P: usize> borsh::BorshDeserialize for HyperLogLog<P> {
    fn deserialize_reader<R: std::io::prelude::Read>(reader: &mut R) -> std::io::Result<Self> {
        let v = HyperLogLogVariant::deserialize_reader(reader)?;
        v.try_into().map_err(invalid_data)
    }
}

impl<const P: usize> HyperLogLog<P> {
    // Sort packed u32s for sparse sketches. Dense iteration is already in wire order.
    fn sorted_entries<I>(&self, len: usize, index: impl Fn(usize) -> I) -> Vec<(I, u8)> {
        if self.is_sparse() {
            let mut slots = Vec::with_capacity(len);
            self.for_each_register(|i, r| slots.push(((i as u32) << 8) | u32::from(r)));
            slots.sort_unstable();
            return slots
                .into_iter()
                .map(|s| (index((s >> 8) as usize), s as u8))
                .collect();
        }
        let mut data = Vec::with_capacity(len);
        self.for_each_register(|i, r| data.push((index(i), r)));
        data
    }

    /// Merges a Borsh-serialized [`HyperLogLog`] into this one.
    ///
    /// Equivalent to `self.merge(&HyperLogLog::<P>::deserialize_reader(reader)?)` and consumes
    /// the same bytes, but sparse sketches are applied entry by entry instead of being expanded
    /// into a dense register array first.
    ///
    /// Returns an error for registers out of range for `P`. A sparse input is checked before
    /// it is applied, so the sketch is unchanged on that error. A full input has its register
    /// count checked first, but its register values only while merging, so after a value error
    /// the sketch may hold invalid registers and should be discarded.
    pub fn merge_borsh_reader<R: std::io::prelude::Read>(
        &mut self,
        reader: &mut R,
    ) -> std::io::Result<()> {
        let v = borsh::BorshDeserialize::deserialize_reader(reader)?;
        self.merge_variant(v).map_err(invalid_data)
    }

    /// Raises each register to at least its value in `variant`, after validating a sparse
    /// `variant` or while validating a full one.
    fn merge_variant(&mut self, variant: HyperLogLogVariant) -> Result<(), String> {
        match variant {
            HyperLogLogVariant::Empty => {}
            HyperLogLogVariant::Sparse { data } => self.merge_sparse(&data)?,
            HyperLogLogVariant::SparseWide { data } => self.merge_sparse(&data)?,
            HyperLogLogVariant::Full(registers) => {
                check_full::<P>(&registers)?;
                // Validated while merging: a bad value leaves the sketch merged with it.
                let max =
                    crate::hyperloglog::merge_registers(self.dense_registers_mut(), &registers);
                check_value::<P>(max)?;
            }
        }
        Ok(())
    }

    /// Raises each register in `sparse` (index, value) to at least that value.
    fn merge_sparse<I: Copy + Into<u32> + std::fmt::Display>(
        &mut self,
        sparse: &[(I, u8)],
    ) -> Result<(), String> {
        for &(index, value) in sparse {
            if Into::<u32>::into(index) as usize >= Self::number_registers() {
                return Err(format!(
                    "sparse HyperLogLog register index {index} out of range for P = {P}"
                ));
            }
            check_value::<P>(value)?;
        }
        self.reserve_sparse(sparse.len());
        for &(index, value) in sparse {
            if value != 0 {
                self.set_max(Into::<u32>::into(index) as usize, value);
            }
        }
        Ok(())
    }
}

fn check_full<const P: usize>(registers: &[u8]) -> Result<(), String> {
    if registers.len() != HyperLogLog::<P>::number_registers() {
        return Err(format!(
            "full HyperLogLog has {} registers, expected {} for P = {P}",
            registers.len(),
            HyperLogLog::<P>::number_registers()
        ));
    }
    Ok(())
}

/// Registers hold at most `65 - P`.
fn check_value<const P: usize>(value: u8) -> Result<(), String> {
    if value as usize > HyperLogLog::<P>::max_rank() {
        return Err(format!(
            "HyperLogLog register value {value} out of range for P = {P}"
        ));
    }
    Ok(())
}

fn invalid_data(message: String) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use crate::HyperLogLog;

    const P: usize = 14;

    #[test]
    fn test_serde() {
        let mut hll = HyperLogLog::<P>::new();
        json_serde_equal(&hll);

        for i in 0..100000 {
            hll.add_object(&(i % 200));
        }
        json_serde_equal(&hll);

        let hll = HyperLogLog::<P>::with_registers(vec![1; 1 << P]);
        json_serde_equal(&hll);
    }

    fn borsh_bytes<const Q: usize>(hll: &HyperLogLog<Q>) -> Vec<u8> {
        let mut bytes = Vec::new();
        borsh::BorshSerialize::serialize(hll, &mut bytes).unwrap();
        bytes
    }

    #[test]
    fn test_merge_borsh_reader_matches_deserialize_then_merge() {
        // Empty, sparse (< 1/3 registers set) and full encodings.
        for n in [0, 1, 100, 3_000, 100_000] {
            let mut base = HyperLogLog::<P>::new();
            let mut other = HyperLogLog::<P>::new();
            for i in 0..n {
                base.add_object(&(i * 2));
                other.add_object(&(i * 3));
            }
            // Trailing bytes must be left in the reader, as with `deserialize_reader`.
            let mut bytes = borsh_bytes(&other);
            bytes.extend_from_slice(&[0xAB, 0xCD]);

            let mut expected = base.clone();
            let mut reader = bytes.as_slice();
            expected.merge(
                &<HyperLogLog<P> as borsh::BorshDeserialize>::deserialize_reader(&mut reader)
                    .unwrap(),
            );
            let expected_rest = reader;

            let mut got = base;
            let mut reader = bytes.as_slice();
            got.merge_borsh_reader(&mut reader).unwrap();
            assert!(got == expected, "n = {n}");
            assert_eq!(reader, expected_rest, "n = {n}");
        }
    }

    #[test]
    fn test_merge_borsh_reader_rejects_out_of_range() {
        let mut small = HyperLogLog::<4>::new();
        let mut large = HyperLogLog::<P>::new();
        large.add_hash(u64::MAX);
        // Sparse entry with register index >= 2^4.
        let bytes = borsh_bytes(&large);
        let err = small.merge_borsh_reader(&mut bytes.as_slice()).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("register index 16383"), "{err}");
        // Full register array of the wrong length.
        let full = HyperLogLog::<P>::with_registers(vec![1; 1 << P]);
        let bytes = borsh_bytes(&full);
        let err = small.merge_borsh_reader(&mut bytes.as_slice()).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(
            err.to_string().contains("has 16384 registers, expected 16"),
            "{err}"
        );
    }

    #[test]
    fn test_sparse_wide_indexes_round_trip() {
        // Index 0x2_ABCD does not fit in the u16 of `Sparse`.
        let mut hll = HyperLogLog::<18>::new();
        hll.add_hash(0x2_ABCD);
        hll.add_hash(0x4_0000_0001);
        let bytes = borsh_bytes(&hll);
        assert_eq!(bytes[0], 3, "SparseWide variant");
        let back = <HyperLogLog<18> as borsh::BorshDeserialize>::deserialize(&mut &bytes[..]);
        assert!(back.unwrap() == hll);
        json_serde_equal(&hll);

        let mut merged = HyperLogLog::<18>::new();
        merged.merge_borsh_reader(&mut bytes.as_slice()).unwrap();
        assert!(merged == hll);
        assert_eq!(
            merged.get_registers()[0x2_ABCD],
            hll.get_registers()[0x2_ABCD]
        );
    }

    #[test]
    fn test_rejects_out_of_range_values() {
        let mut base = HyperLogLog::<P>::new();
        base.add_hash(5);
        let before = base.clone();

        // Valid first entry, then a value above 65 - P.
        let mut bad = Vec::new();
        borsh::BorshSerialize::serialize(&1u8, &mut bad).unwrap();
        borsh::BorshSerialize::serialize(&vec![(1u16, 3u8), (2, 52)], &mut bad).unwrap();
        let err = base.merge_borsh_reader(&mut bad.as_slice()).unwrap_err();
        assert!(err.to_string().contains("value 52 out of range"), "{err}");
        assert!(base == before);
        assert!(<HyperLogLog<P> as borsh::BorshDeserialize>::deserialize(&mut &bad[..]).is_err());

        let mut registers = vec![1u8; 1 << P];
        registers[9] = 60;
        let full = borsh_bytes(&HyperLogLog::<P>::with_registers(registers));
        assert!(base.merge_borsh_reader(&mut full.as_slice()).is_err());
        assert!(<HyperLogLog<P> as borsh::BorshDeserialize>::deserialize(&mut &full[..]).is_err());
    }

    fn check_compatible_with_0_0_5<const Q: usize>() {
        use simple_hll_005::HyperLogLog as Old;
        for n in [0, 1, 10, 100, 1_000, 3_000, 6_000, 100_000] {
            let mut new = HyperLogLog::<Q>::new();
            let mut old = Old::<Q>::new();
            // Same hashes for both: this compares the sketch and its encoding, not the hash.
            for i in 0..n as u64 {
                let hash = (i + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29);
                new.add_hash(hash);
                old.add_hash(hash);
            }
            assert_eq!(new.count(), old.count(), "P={Q} n={n}");

            let bytes = borsh_bytes(&new);
            assert_eq!(bytes, borsh::to_vec(&old).unwrap(), "P={Q} n={n}");
            let json = serde_json::to_string(&new).unwrap();
            assert_eq!(json, serde_json::to_string(&old).unwrap(), "P={Q} n={n}");

            let back: Old<Q> = borsh::from_slice(&bytes).unwrap();
            assert_eq!(back.get_registers(), &new.get_registers()[..]);
            let mut merged = HyperLogLog::<Q>::new();
            merged.merge_borsh_reader(&mut bytes.as_slice()).unwrap();
            assert_eq!(merged.get_registers(), old.get_registers());
        }
    }

    #[test]
    fn test_compatible_with_0_0_5() {
        check_compatible_with_0_0_5::<4>();
        check_compatible_with_0_0_5::<12>();
        check_compatible_with_0_0_5::<14>();
        check_compatible_with_0_0_5::<16>();
    }

    fn json_serde_equal<T>(t: &T)
    where
        T: serde::Serialize + for<'a> serde::Deserialize<'a> + Eq,
    {
        let val = serde_json::to_vec(t).unwrap();
        let new_t: T = serde_json::from_slice(&val).unwrap();
        assert!(t == &new_t)
    }

    // #[test]
    // #[cfg(target_os = "linux")]
    // fn test_back_compat() {
    //     let mut hll = HyperLogLog::<P>::new();

    //     for i in 0..1000000 {
    //         hll.add_object(&i);
    //     }

    //     for i in 0..1000000 {
    //         hll.add_object(&i);
    //     }

    //     let s: u64 = hll.registers.iter().map(|x| *x as u64).sum();
    //     assert_eq!(s, 118702);

    //     for i in 0..2000000 {
    //         hll.add_object(&i);
    //     }
    //     let s: u64 = hll.registers.iter().map(|x| *x as u64).sum();
    //     assert_eq!(s, 135525);
    // }
}
