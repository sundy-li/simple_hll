//! Frozen copies of the `ahash` 0.8.12 hash that `add_object` used up to simple_hll 0.0.5.
//!
//! 0.0.5's output therefore depended on the build: `ahash` uses an AES algorithm when the target
//! has the `aes` feature (`-C target-cpu=native` on most x86 machines), a "fallback" one
//! otherwise, shortcuts for integers and owned `String` / `Vec<u8>` on nightly compilers, and
//! its output changed between 0.8 patch releases. So the same value hashed with the same fixed
//! seeds gave different registers in different builds, and merging them silently overcounted.
//!
//! [`FrozenAHash`] reproduces the fallback hash as a stable compiler built it, and
//! [`FrozenAHashNightly`] as a nightly compiler built it. Neither depends on the target
//! features or the `ahash` version. `add_object` picks one from the compiler channel at build
//! time (see `build.rs`), so it hashes as 0.0.5 did on that channel; pass either hash to
//! `add_object_by_hasher` to pin one independent of the channel.
//!
//! The code is a minimal copy of `ahash` 0.8.12 (`fallback_hash.rs`, `specialize.rs`,
//! `random_state.rs`, `operations.rs`), Copyright (c) 2018 Tom Kaitchuck, licensed under
//! Apache-2.0 OR MIT.

use core::any::type_name;
use core::hash::{Hash, Hasher as _};

/// The seeds simple_hll has always passed to `ahash::RandomState::with_seeds`.
const SEEDS: [u64; 4] = [
    0x355e438b4b1478c7,
    0xd0e8453cd135b473,
    0xf7b252066a57836a,
    0xb8a829e3713c09bf,
];

/// `ahash::random_state::PI2`, mixed into the seeds by `RandomState::with_seeds`.
const PI2: [u64; 4] = [
    0x4528_21e6_38d0_1377,
    0xbe54_66cf_34e9_0c6c,
    0xc0ac_29b7_c97c_50dd,
    0x3f84_d5b5_b547_0917,
];

const MULTIPLE: u64 = 6364136223846793005;
const ROT: u32 = 23;

/// The hash simple_hll 0.0.5 gave when built with a **stable** compiler, and the default of
/// `HyperLogLog::add_object` unless the crate is compiled with a nightly (or dev) compiler.
///
/// That is `ahash` 0.8.12 `RandomState::with_seeds(..).hash_one(x)` with simple_hll's fixed
/// seeds, on a 64-bit little-endian target without the `aes` target feature. Its output does
/// not depend on the build: any compiler channel, target features or target.
///
/// It differs from [`FrozenAHashNightly`] only for integers (and references to them) and for
/// `String` / `Vec<u8>` passed by value. Pass it to `HyperLogLog::add_object_by_hasher` to get
/// this hash on a nightly compiler too.
///
/// Like any hash fed through [`Hash`], the output also depends on how std's `Hash` impls feed
/// the hasher. They have not changed in practice; this crate's golden tests would catch it.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrozenAHash;

impl crate::Hasher for FrozenAHash {
    #[inline]
    fn hll_hash<T: Hash>(x: T) -> u64 {
        let mut state = State::new();
        x.hash(&mut state);
        state.finish()
    }
}

/// The hash simple_hll 0.0.5 gave when built with a **nightly** compiler (as Databend builds
/// it), and the default of `HyperLogLog::add_object` when the crate is compiled with a nightly
/// (or dev) compiler.
///
/// Same as [`FrozenAHash`], plus the shortcuts that `ahash` 0.8.12's nightly-only
/// specialization takes: integers (`u8` to `u128`, `i8` to `i128`, `usize`, `isize`, and
/// references to them) finish without the final rotation, and `String` / `Vec<u8>` passed by
/// value hash only their bytes. Every other input hashes as with [`FrozenAHash`], for example
/// `&str`, `&String`, tuples and `&&u64`.
///
/// Its output does not depend on the build either, so it also works with a stable compiler:
/// pass it to `HyperLogLog::add_object_by_hasher`.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrozenAHashNightly;

impl crate::Hasher for FrozenAHashNightly {
    #[inline]
    fn hll_hash<T: Hash>(x: T) -> u64 {
        let mut state = State::new();
        match Shortcut::of::<T>() {
            Shortcut::None => {
                x.hash(&mut state);
                state.finish()
            }
            // `ahash` hashes these with `AHasherU64` / `AHasherFixed`, which update the state
            // as `AHasher` does, but finish without the final rotation.
            Shortcut::Fixed => {
                x.hash(&mut state);
                state.short_finish()
            }
            Shortcut::Str => {
                let mut state = StrState(state);
                x.hash(&mut state);
                state.0.finish()
            }
        }
    }
}

/// The default hash of `HyperLogLog::add_object`, selected by `build.rs` from the compiler
/// channel: [`FrozenAHashNightly`] on a nightly or dev compiler, [`FrozenAHash`] otherwise.
#[cfg(simple_hll_nightly)]
pub(crate) type DefaultAHash = FrozenAHashNightly;
#[cfg(not(simple_hll_nightly))]
pub(crate) type DefaultAHash = FrozenAHash;

/// The types `ahash`'s nightly-only specialization (`specialize.rs`) hashes differently.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shortcut {
    None,
    Fixed,
    Str,
}

impl Shortcut {
    /// Detected by name because stable Rust has no specialization, and `TypeId` would need
    /// `T: 'static`. The name of a primitive type is the type itself; a path-qualified user
    /// type can not collide with it. Constant per `T`, so this folds away.
    #[inline(always)]
    fn of<T: ?Sized>() -> Self {
        let name = type_name::<T>();
        let name = name.strip_prefix('&').unwrap_or(name);
        let by_value = !type_name::<T>().starts_with('&');
        match name {
            "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64" | "u128" | "i128"
            | "usize" | "isize" => Shortcut::Fixed,
            // `ahash` specializes `String` and `Vec<u8>`, but not references to them.
            "alloc::string::String" | "alloc::vec::Vec<u8>" if by_value => Shortcut::Str,
            _ => Shortcut::None,
        }
    }
}

#[inline(always)]
const fn folded_multiply(s: u64, by: u64) -> u64 {
    let result = (s as u128).wrapping_mul(by as u128);
    (result as u64) ^ ((result >> 64) as u64)
}

#[inline(always)]
fn read_u64(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(data[at..at + 8].try_into().unwrap())
}

/// `ahash::operations::read_small`, for at most 8 bytes.
#[inline(always)]
fn read_small(data: &[u8]) -> [u64; 2] {
    let len = data.len();
    match len {
        0 => [0, 0],
        1 => [data[0] as u64; 2],
        2 | 3 => [
            u16::from_le_bytes([data[0], data[1]]) as u64,
            data[len - 1] as u64,
        ],
        _ => [
            u32::from_le_bytes(data[..4].try_into().unwrap()) as u64,
            u32::from_le_bytes(data[len - 4..].try_into().unwrap()) as u64,
        ],
    }
}

/// `ahash::fallback_hash::AHasher` keyed with [`SEEDS`].
struct State {
    buffer: u64,
    pad: u64,
    extra_keys: [u64; 2],
}

impl State {
    #[inline(always)]
    fn new() -> Self {
        // `RandomState::with_seeds` xors in PI2; `AHasher::from_random_state` takes
        // (buffer, pad, extra_keys) = (k1, k0, [k2, k3]).
        State {
            buffer: SEEDS[1] ^ PI2[1],
            pad: SEEDS[0] ^ PI2[0],
            extra_keys: [SEEDS[2] ^ PI2[2], SEEDS[3] ^ PI2[3]],
        }
    }

    #[inline(always)]
    fn update(&mut self, new_data: u64) {
        self.buffer = folded_multiply(new_data ^ self.buffer, MULTIPLE);
    }

    /// Takes a 128-bit block as its (low, high) halves.
    #[inline(always)]
    fn large_update(&mut self, low: u64, high: u64) {
        let combined = folded_multiply(low ^ self.extra_keys[0], high ^ self.extra_keys[1]);
        self.buffer = (self.buffer.wrapping_add(self.pad) ^ combined).rotate_left(ROT);
    }

    #[inline(always)]
    fn short_finish(&self) -> u64 {
        folded_multiply(self.buffer, self.pad)
    }
}

impl core::hash::Hasher for State {
    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.update(i as u64);
    }

    #[inline]
    fn write_u16(&mut self, i: u16) {
        self.update(i as u64);
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.update(i as u64);
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.update(i);
    }

    #[inline]
    fn write_u128(&mut self, i: u128) {
        self.large_update(i as u64, (i >> 64) as u64);
    }

    /// As a `u64` on every target, as `ahash` does on 64-bit ones.
    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.update(i as u64);
    }

    #[inline]
    fn write(&mut self, input: &[u8]) {
        let mut data = input;
        let len = data.len();
        self.buffer = self.buffer.wrapping_add(len as u64).wrapping_mul(MULTIPLE);
        if len > 16 {
            self.large_update(read_u64(data, len - 16), read_u64(data, len - 8));
            while data.len() > 16 {
                self.large_update(read_u64(data, 0), read_u64(data, 8));
                data = &data[16..];
            }
        } else if len > 8 {
            self.large_update(read_u64(data, 0), read_u64(data, len - 8));
        } else {
            let [low, high] = read_small(data);
            self.large_update(low, high);
        }
    }

    #[inline]
    fn finish(&self) -> u64 {
        let rot = (self.buffer & 63) as u32;
        folded_multiply(self.buffer, self.pad).rotate_left(rot)
    }
}

/// `ahash::fallback_hash::AHasherStr`: hashes the bytes of a `String` or `Vec<u8>` and ignores
/// the length prefix and terminator that their `Hash` impls also write.
struct StrState(State);

impl core::hash::Hasher for StrState {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        if bytes.len() > 8 {
            self.0.write(bytes)
        } else {
            let value = read_small(bytes);
            self.0.buffer =
                folded_multiply(value[0] ^ self.0.buffer, value[1] ^ self.0.extra_keys[1]);
            self.0.pad = self.0.pad.wrapping_add(bytes.len() as u64);
        }
    }

    #[inline]
    fn write_u8(&mut self, _i: u8) {}

    #[inline]
    fn write_u16(&mut self, _i: u16) {}

    #[inline]
    fn write_u32(&mut self, _i: u32) {}

    #[inline]
    fn write_u64(&mut self, _i: u64) {}

    #[inline]
    fn write_u128(&mut self, _i: u128) {}

    #[inline]
    fn write_usize(&mut self, _i: usize) {}

    #[inline]
    fn finish(&self) -> u64 {
        self.0.finish()
    }
}

#[cfg(test)]
// `&x` and `x` take different `ahash` paths, so the borrows are the point.
#[allow(clippy::needless_borrows_for_generic_args, clippy::needless_borrow)]
mod tests {
    use super::{FrozenAHash, FrozenAHashNightly};
    use crate::Hasher;

    fn s<T: core::hash::Hash>(x: T) -> u64 {
        FrozenAHash::hll_hash(x)
    }

    fn n<T: core::hash::Hash>(x: T) -> u64 {
        FrozenAHashNightly::hll_hash(x)
    }

    /// `input => stable, nightly`: `ahash` 0.8.12 `RandomState::with_seeds(SEEDS).hash_one(input)`
    /// built for x86_64-unknown-linux-gnu without AES, with the stable 1.99.1 compiler and with
    /// nightly-2026-10-25.
    macro_rules! check_golden {
        ($($input:expr => $stable:literal, $nightly:literal;)*) => {{
            $(
                assert_eq!(s($input), $stable, "FrozenAHash({})", stringify!($input));
                assert_eq!(n($input), $nightly, "FrozenAHashNightly({})", stringify!($input));
            )*
        }};
    }

    #[test]
    fn test_matches_ahash_0_8_12_golden_values() {
        let long: String = (0..100u8).map(|i| (b'a' + i % 26) as char).collect();
        check_golden! {
            &0u8 => 0x41619be5eee1c6ba, 0x0cdf2f770e35d20b;
            &255u8 => 0xea820afa857f4a3a, 0x7d42bfa51d754105;
            &1u16 => 0xd75776414242a799, 0xd75776414242a799;
            &65535u16 => 0x1da9e3ad9c27c027, 0x1d6ce13e0138ed4f;
            &7u32 => 0x0fd35fc29d8f4c30, 0xfd35fc29d8f4c300;
            &u32::MAX => 0xda139ae7a3757abe, 0xaf57db42735cf46e;
            &0u64 => 0x41619be5eee1c6ba, 0x0cdf2f770e35d20b;
            &42u64 => 0x7392f4b2187c223f, 0x30f8447ee725e964;
            &u64::MAX => 0x77c79efc0a387977, 0xbbbe3cf7e051c3cb;
            &-1i8 => 0xea820afa857f4a3a, 0x7d42bfa51d754105;
            &-2i16 => 0xbb7dc31d89af74b0, 0xbb7dc31d89af74b0;
            &-3i32 => 0xa59f85e16da9cac6, 0x2b1a967e1785b6a7;
            &-4i64 => 0x24847dc2f828cafd, 0x92423ee17c14657e;
            &i64::MIN => 0xa8872e1dec2d2a48, 0xb877b0b4a922a21c;
            &0u128 => 0x9e8e9bfd86523c1c, 0x3c1c9e8e9bfd8652;
            &u128::MAX => 0xd851ed006522c48f, 0x8fd851ed006522c4;
            &-5i128 => 0x3082c353f0becab0, 0xd9560610586a7e17;
            &0usize => 0x41619be5eee1c6ba, 0x0cdf2f770e35d20b;
            &12345usize => 0x36034c506394b701, 0x296e026c0698a0c7;
            &-6isize => 0xdc4a37171c88a560, 0x5c722295837128dc;
            42u64 => 0x7392f4b2187c223f, 0x30f8447ee725e964;
            7u8 => 0x0fd35fc29d8f4c30, 0xfd35fc29d8f4c300;
            -9i32 => 0x8c7dd2fd32ea369f, 0x31f74bf4cba8da7e;
            5u128 => 0xcbfe0f0f4e06de9d, 0x036f4ee5ff0787a7;
            3usize => 0x4114661e9d602b38, 0x0f4eb0159c208a33;
            &true => 0xd75776414242a799, 0xd75776414242a799;
            &'x' => 0xd810f780b706e86c, 0xd810f780b706e86c;
            &() => 0xc4c090dc4bddc550, 0xc4c090dc4bddc550;
            &(1u32, 2u64) => 0xdaa0a514d5febde7, 0xdaa0a514d5febde7;
            &Some(3u64) => 0x74c2f1363186b60f, 0x74c2f1363186b60f;
            &None::<u64> => 0x41619be5eee1c6ba, 0x41619be5eee1c6ba;
            &[1u64, 2, 3] => 0x9e46317da5866dcc, 0x9e46317da5866dcc;
            "" => 0xce40d8881d5fde0f, 0xce40d8881d5fde0f;
            "a" => 0x0089501cf514df12, 0x0089501cf514df12;
            "ab" => 0xf2e940a0758467d4, 0xf2e940a0758467d4;
            "abc" => 0x3d9cc0d9b2dad4f6, 0x3d9cc0d9b2dad4f6;
            "abcd" => 0xd1504ca9627bb0c3, 0xd1504ca9627bb0c3;
            "abcdefg" => 0xe5d05385b2abbdeb, 0xe5d05385b2abbdeb;
            "abcdefgh" => 0x4c992ac47c2301db, 0x4c992ac47c2301db;
            "abcdefghi" => 0x19eb4e9dce8189db, 0x19eb4e9dce8189db;
            "0123456789abcdef" => 0xf089ba18d832c471, 0xf089ba18d832c471;
            "0123456789abcdefg" => 0x87dd54d0bffb2b1c, 0x87dd54d0bffb2b1c;
            "the quick brown fox jumps over the lazy dog" => 0x4886ce6aa227e011, 0x4886ce6aa227e011;
            &&long[..33] => 0x7712f35a6e94c075, 0x7712f35a6e94c075;
            &long[..64] => 0xb880cb5a4be4c893, 0xb880cb5a4be4c893;
            &long[..65] => 0xebdaf20c0dab2bb6, 0xebdaf20c0dab2bb6;
            &long[..] => 0x682c9c735c60245a, 0x682c9c735c60245a;
            &String::from("abc") => 0x3d9cc0d9b2dad4f6, 0x3d9cc0d9b2dad4f6;
            &String::new() => 0xce40d8881d5fde0f, 0xce40d8881d5fde0f;
            &&"abc" => 0x3d9cc0d9b2dad4f6, 0x3d9cc0d9b2dad4f6;
            String::from("abc") => 0x3d9cc0d9b2dad4f6, 0x9930001bb3ad783c;
            String::from("abcdefghijk") => 0xd67200f11c981e5b, 0x42c0890c6b67f16e;
            String::new() => 0xce40d8881d5fde0f, 0x07c457690fd8c371;
            &b"bytes"[..] => 0x95a157ad86f61b0c, 0x95a157ad86f61b0c;
            &vec![1u8, 2, 3] => 0x00522eb99b0e94f1, 0x00522eb99b0e94f1;
            vec![1u8, 2, 3] => 0x00522eb99b0e94f1, 0xc481aa2147f27622;
            vec![9u8; 20] => 0xfcad1547a977e03c, 0x5af33ec254ea3a61;
            &vec![1u32, 2] => 0xdf34952d5c39393c, 0xdf34952d5c39393c;
            &(String::from("k"), 1i64) => 0xdf0f3a41d716ae9f, 0xdf0f3a41d716ae9f;
            &[0u8; 0][..] => 0x77f78583cce91370, 0x77f78583cce91370;
        }
    }

    /// Compares with the `ahash` 0.8.12 dev-dependency when this build uses the same `ahash`
    /// algorithm: no AES. `ahash` takes its integer and owned-bytes shortcuts on nightly only,
    /// so on this build `hash_one` matches one of the two frozen hashes for those inputs, and
    /// its unspecialized `build_hasher` path always matches [`FrozenAHash`].
    #[test]
    fn test_matches_ahash_0_8_12() {
        use core::hash::BuildHasher;
        if cfg!(any(target_feature = "aes", target_endian = "big")) {
            return;
        }
        let seed = ahash::RandomState::with_seeds(
            super::SEEDS[0],
            super::SEEDS[1],
            super::SEEDS[2],
            super::SEEDS[3],
        );
        let generic = |x: &dyn Fn(&mut ahash::AHasher)| {
            let mut hasher = seed.build_hasher();
            x(&mut hasher);
            core::hash::Hasher::finish(&hasher)
        };
        let specialized = seed.hash_one(42u64) != generic(&|h| core::hash::Hash::hash(&42u64, h));
        // `build.rs` reads the compiler channel the same way `ahash`'s build script does.
        assert_eq!(
            cfg!(simple_hll_nightly),
            specialized,
            "build.rs and ahash disagree on the compiler channel"
        );
        // What `hash_one` gives on this build, for inputs `ahash` may specialize.
        let channel = |x: u64, frozen_stable: u64, frozen_nightly: u64| {
            assert_eq!(
                x,
                if specialized {
                    frozen_nightly
                } else {
                    frozen_stable
                }
            );
        };

        let mut x = 0x9E37_79B9_7F4A_7C15_u64;
        for len in 0..300 {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let bytes: Vec<u8> = (0..len).map(|i| (x >> (i % 8 * 8)) as u8).collect();
            let text = String::from_utf8_lossy(&bytes).into_owned();
            // Never specialized: both frozen hashes match `ahash` on any compiler.
            for (got, expected) in [
                (s(&bytes), seed.hash_one(&bytes)),
                (n(&bytes), seed.hash_one(&bytes)),
                (s(&bytes[..]), seed.hash_one(&bytes[..])),
                (n(&bytes[..]), seed.hash_one(&bytes[..])),
                (s(text.as_str()), seed.hash_one(text.as_str())),
                (n(text.as_str()), seed.hash_one(text.as_str())),
                (s(&text), seed.hash_one(&text)),
                (n(&text), seed.hash_one(&text)),
                (s(&(x, &text)), seed.hash_one(&(x, &text))),
                (n(&(x, &text)), seed.hash_one(&(x, &text))),
                (s(&Some(x)), seed.hash_one(&Some(x))),
                (n(&Some(x)), seed.hash_one(&Some(x))),
                (s(&&x), seed.hash_one(&&x)),
                (n(&&x), seed.hash_one(&&x)),
            ] {
                assert_eq!(got, expected, "len {len}");
            }
            // Specialized on nightly only.
            channel(seed.hash_one(&x), s(&x), n(&x));
            channel(seed.hash_one(x as i32), s(x as i32), n(x as i32));
            channel(seed.hash_one(&(x as u8)), s(&(x as u8)), n(&(x as u8)));
            let wide = (x as u128) << 64 | 7;
            channel(seed.hash_one(&wide), s(&wide), n(&wide));
            channel(
                seed.hash_one(&(x as usize)),
                s(&(x as usize)),
                n(&(x as usize)),
            );
            channel(
                seed.hash_one(text.clone()),
                s(text.clone()),
                n(text.clone()),
            );
            channel(
                seed.hash_one(bytes.clone()),
                s(bytes.clone()),
                n(bytes.clone()),
            );
            // The unspecialized path is the stable one, on any compiler.
            assert_eq!(s(&x), generic(&|h| core::hash::Hash::hash(&x, h)));
            assert_eq!(
                s(text.clone()),
                generic(&|h| core::hash::Hash::hash(&text, h))
            );
        }
    }

    #[test]
    fn test_add_object_uses_channel_hash() {
        let mut a = crate::HyperLogLog::<14>::new();
        let mut b = crate::HyperLogLog::<14>::new();
        let mut c = crate::HyperLogLog::<14>::new();
        let mut d = crate::HyperLogLog::<14>::new();
        for i in 0..1000u64 {
            a.add_object(&i);
            if cfg!(simple_hll_nightly) {
                b.add_hash(n(&i));
            } else {
                b.add_hash(s(&i));
            }
            // `&str` hashes the same under both.
            a.add_object("s");
            b.add_hash(s("s"));
            c.add_object_by_hasher::<_, FrozenAHashNightly>(&i);
            d.add_hash(n(&i));
            c.add_object_by_hasher::<_, FrozenAHashNightly>("s");
            d.add_hash(n("s"));
        }
        assert!(a == b);
        assert!(c == d);
        if cfg!(simple_hll_nightly) {
            assert!(a == c, "a nightly build hashes with FrozenAHashNightly");
        } else {
            assert!(a != c, "a stable build hashes with FrozenAHash");
        }
    }

    /// Without AES, `add_object` hashes as 0.0.5 did in this build: same compiler, and `ahash`
    /// 0.8.12 pinned by the dev-dependency.
    #[test]
    fn test_add_object_matches_0_0_5_in_this_build() {
        if cfg!(any(target_feature = "aes", target_endian = "big")) {
            return;
        }
        let mut new = crate::HyperLogLog::<14>::new();
        let mut old = simple_hll_005::HyperLogLog::<14>::new();
        for i in 0..1000u64 {
            new.add_object(&i);
            old.add_object(&i);
            new.add_object("s");
            old.add_object("s");
        }
        assert_eq!(&new.get_registers()[..], old.get_registers());
    }

    /// `legacy-ahash` hashes exactly as 0.0.5 did in the same build, AES or not.
    #[cfg(feature = "legacy-ahash")]
    #[test]
    fn test_legacy_ahash_matches_0_0_5() {
        let mut new = crate::HyperLogLog::<14>::new();
        let mut old = simple_hll_005::HyperLogLog::<14>::new();
        for i in 0..1000u64 {
            new.add_object_by_hasher::<_, ahash::AHasher>(&i);
            old.add_object(&i);
            let text = format!("value-{i}");
            new.add_object_by_hasher::<_, ahash::AHasher>(text.as_str());
            old.add_object(text.as_str());
        }
        assert_eq!(&new.get_registers()[..], old.get_registers());
    }
}
