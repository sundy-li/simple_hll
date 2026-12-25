use crate::HyperLogLog;

#[derive(serde::Serialize, borsh::BorshSerialize)]
enum HyperLogLogVariantRef<'a> {
    Empty,
    Sparse { data: Vec<(u16, u8)> },
    Full(&'a Vec<u8>),
}

#[derive(serde::Deserialize, borsh::BorshDeserialize)]
enum HyperLogLogVariant {
    Empty,
    Sparse { data: Vec<(u16, u8)> },
    Full(Vec<u8>),
}

impl<const P: usize> From<HyperLogLogVariant> for HyperLogLog<P> {
    fn from(value: HyperLogLogVariant) -> Self {
        match value {
            HyperLogLogVariant::Empty => HyperLogLog::<P>::new(),
            HyperLogLogVariant::Sparse { data } => {
                let mut registers = vec![0; 1 << P];
                for (index, val) in data {
                    registers[index as usize] = val;
                }

                HyperLogLog::<P>::with_registers(registers)
            }
            HyperLogLogVariant::Full(registers) => HyperLogLog::<P>::with_registers(registers),
        }
    }
}

impl<'a, const P: usize> From<&'a HyperLogLog<P>> for HyperLogLogVariantRef<'a> {
    fn from(hll: &'a HyperLogLog<P>) -> Self {
        let none_empty_registers = HyperLogLog::<P>::number_registers() - hll.num_empty_registers();

        if none_empty_registers == 0 {
            HyperLogLogVariantRef::Empty
        } else if none_empty_registers * 3 <= HyperLogLog::<P>::number_registers() {
            // If the number of empty registers is larger enough, we can use sparse serialize to reduce the binary size
            // each register in sparse format will occupy 3 bytes, 2 for register index and 1 for register value.
            let sparse_data: Vec<(u16, u8)> = hll
                .registers
                .iter()
                .enumerate()
                .filter_map(|(index, &value)| {
                    if value != 0 {
                        Some((index as u16, value))
                    } else {
                        None
                    }
                })
                .collect();

            HyperLogLogVariantRef::Sparse { data: sparse_data }
        } else {
            HyperLogLogVariantRef::Full(&hll.registers)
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
        Ok(v.into())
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
        Ok(v.into())
    }
}

impl<const P: usize> HyperLogLog<P> {
    /// Merges a Borsh-serialized [`HyperLogLog`] into this one.
    ///
    /// Equivalent to `self.merge(&HyperLogLog::<P>::deserialize_reader(reader)?)` and consumes
    /// the same bytes, but sparse sketches are applied entry by entry instead of being expanded
    /// into a dense register array first.
    pub fn merge_borsh_reader<R: std::io::prelude::Read>(
        &mut self,
        reader: &mut R,
    ) -> std::io::Result<()> {
        match borsh::BorshDeserialize::deserialize_reader(reader)? {
            HyperLogLogVariant::Empty => Ok(()),
            HyperLogLogVariant::Sparse { data } => self.merge_sparse(&data),
            HyperLogLogVariant::Full(registers) => {
                if registers.len() != Self::number_registers() {
                    return Err(invalid_data(format!(
                        "full HyperLogLog has {} registers, expected {} for P = {P}",
                        registers.len(),
                        Self::number_registers()
                    )));
                }
                crate::hyperloglog::merge_registers(&mut self.registers, &registers);
                Ok(())
            }
        }
    }

    /// Raises each register in `sparse` (index, value) to at least that value.
    fn merge_sparse(&mut self, sparse: &[(u16, u8)]) -> std::io::Result<()> {
        for &(index, value) in sparse {
            let Some(register) = self.registers.get_mut(index as usize) else {
                return Err(invalid_data(format!(
                    "sparse HyperLogLog register index {index} out of range for P = {P}"
                )));
            };
            *register = (*register).max(value);
        }
        Ok(())
    }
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
