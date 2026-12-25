mod hash;
mod hyperloglog;
mod sparse;

#[cfg(feature = "serde_borsh")]
mod serde;

pub use hash::{FrozenAHash, FrozenAHashNightly};
use hyperloglog::DEFAULT_P;

pub type HyperLogLog<const P: usize = DEFAULT_P> = hyperloglog::HyperLogLog<P>;

use core::hash::Hash;
pub trait Hasher {
    fn hll_hash<T: Hash>(x: T) -> u64
    where
        Self: Sized;
}

/// The hash `add_object` used up to 0.0.5, which depends on how `ahash` is built: its version,
/// the `aes` target feature and the compiler channel. Only for reading sketches written by
/// such a build that neither [`FrozenAHash`] nor [`FrozenAHashNightly`] reproduces, such as
/// one with AES enabled.
#[cfg(feature = "legacy-ahash")]
impl Hasher for ahash::AHasher {
    fn hll_hash<T: Hash>(x: T) -> u64 {
        const SEED: ahash::RandomState = ahash::RandomState::with_seeds(
            0x355e438b4b1478c7_u64,
            0xd0e8453cd135b473_u64,
            0xf7b252066a57836a_u64,
            0xb8a829e3713c09bf_u64,
        );
        SEED.hash_one(x)
    }
}
