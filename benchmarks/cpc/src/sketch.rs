use datasketches::cpc::{CpcSketch, CpcUnion};
use datasketches::hll::{HllSketch, HllType, HllUnion};
use simple_hll::HyperLogLog;

pub type Simple = HyperLogLog<14>;
pub type Hll = HllSketch;
pub struct Cpc<const K: u8>(CpcSketch);

// Static dispatch inside the timed loops. Each union produces one estimate,
// without converting back to a sketch unless the library requires it.
pub trait Sketch: Sized {
    type Union;
    fn build(values: &[u64]) -> Self;
    fn estimate(&self) -> f64;
    fn heap(&self) -> usize;
    fn encode(&self) -> Vec<u8>;
    fn union() -> Self::Union;
    fn merge(dst: &mut Self::Union, src: &Self);
    fn decode_merge(dst: &mut Self::Union, bytes: &[u8]);
    fn finish(dst: Self::Union) -> f64;
}

impl Sketch for Simple {
    type Union = Self;
    fn build(values: &[u64]) -> Self {
        let mut s = Self::new();
        for v in values {
            s.add_object(v);
        }
        s
    }
    fn estimate(&self) -> f64 {
        self.estimate()
    }
    fn heap(&self) -> usize {
        assert!(!self.is_sparse());
        self.get_registers().len()
    }
    fn encode(&self) -> Vec<u8> {
        borsh::to_vec(self).unwrap()
    }
    fn union() -> Self {
        Self::new()
    }
    fn merge(dst: &mut Self, src: &Self) {
        dst.merge(src);
    }
    fn decode_merge(dst: &mut Self, mut bytes: &[u8]) {
        dst.merge_borsh_reader(&mut bytes).unwrap();
    }
    fn finish(dst: Self) -> f64 {
        dst.estimate()
    }
}

impl Sketch for Hll {
    type Union = HllUnion;
    fn build(values: &[u64]) -> Self {
        let mut s = Self::new(14, HllType::Hll8).unwrap();
        for &v in values {
            s.update(v);
        }
        s
    }
    fn estimate(&self) -> f64 {
        self.estimate()
    }
    fn heap(&self) -> usize {
        self.estimated_size()
    }
    fn encode(&self) -> Vec<u8> {
        self.serialize()
    }
    fn union() -> HllUnion {
        HllUnion::new(14).unwrap()
    }
    fn merge(dst: &mut HllUnion, src: &Self) {
        dst.update(src);
    }
    fn decode_merge(dst: &mut HllUnion, bytes: &[u8]) {
        dst.update(&Self::deserialize(bytes).unwrap());
    }
    fn finish(dst: HllUnion) -> f64 {
        dst.estimate()
    }
}

impl<const LG_K: u8> Sketch for Cpc<LG_K> {
    type Union = CpcUnion;
    fn build(values: &[u64]) -> Self {
        let mut s = CpcSketch::new(LG_K).unwrap();
        for &v in values {
            s.update(v);
        }
        Self(s)
    }
    fn estimate(&self) -> f64 {
        self.0.estimate()
    }
    fn heap(&self) -> usize {
        self.0.estimated_size()
    }
    fn encode(&self) -> Vec<u8> {
        self.0.serialize()
    }
    fn union() -> CpcUnion {
        CpcUnion::new(LG_K).unwrap()
    }
    fn merge(dst: &mut CpcUnion, src: &Self) {
        dst.update(&src.0).unwrap();
    }
    fn decode_merge(dst: &mut CpcUnion, bytes: &[u8]) {
        dst.update(&CpcSketch::deserialize(bytes).unwrap()).unwrap();
    }
    fn finish(dst: CpcUnion) -> f64 {
        dst.to_sketch().estimate()
    }
}
