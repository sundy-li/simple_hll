mod hash;
mod hyperloglog;
mod mle;
mod sparse;

#[cfg(feature = "serde_borsh")]
mod serde;

pub use hash::FrozenAHash;
use hyperloglog::DEFAULT_P;

pub type HyperLogLog<const P: usize = DEFAULT_P> = hyperloglog::HyperLogLog<P>;

use core::hash::Hash;
pub trait Hasher {
    fn hll_hash<T: Hash>(x: T) -> u64
    where
        Self: Sized;
}
