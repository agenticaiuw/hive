//! Quantized embedding representation, `Embedder` trait, and vector similarity math.

/// Compact Int8-quantized unit vector (~3.9× smaller than f32 with >=0.999 cosine fidelity).
#[derive(Debug, Clone, PartialEq)]
pub struct QuantizedVec {
    pub dims: u16,
    pub scale: f32,
    pub bytes: Vec<u8>,
}

/// Embedding backend contract (implemented by local neural ONNX and deterministic fallback).
pub trait Embedder: Send + Sync {
    fn model_id(&self) -> &str;
    fn dims(&self) -> usize;
    fn backend_name(&self) -> &str;
    fn embed(&self, text: &str) -> Vec<f32>;

    fn embed_quantized(&self, text: &str) -> QuantizedVec {
        let mut v = self.embed(text);
        l2_normalize(&mut v);
        quantize_i8(&v)
    }
}

/// L2-normalizes a slice in place (leaving zero vectors untouched).
pub fn l2_normalize(v: &mut [f32]) {
    let norm_sq: f32 = v.iter().map(|&x| x * x).sum();
    if norm_sq > 1e-12 {
        let inv = 1.0 / norm_sq.sqrt();
        for x in v.iter_mut() {
            *x *= inv;
        }
    }
}

/// Exact cosine similarity between two f32 vectors.
pub fn cosine_f32(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (mut dot, mut na, mut nb) = (0.0f32, 0.0f32, 0.0f32);
    for (&x, &y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = (na * nb).sqrt();
    if denom > 1e-12 {
        (dot / denom).clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Symmetric per-vector Int8 quantization (`[-127, 127]`) of an L2-normalized vector.
pub fn quantize_i8(unit_vec: &[f32]) -> QuantizedVec {
    let max_abs = unit_vec.iter().map(|x| x.abs()).fold(0.0f32, f32::max);
    let scale = if max_abs > 1e-12 { max_abs / 127.0 } else { 1.0 };
    let inv = if max_abs > 1e-12 { 127.0 / max_abs } else { 0.0 };
    let mut bytes = Vec::with_capacity(unit_vec.len());
    for &x in unit_vec {
        let q = (x * inv).round().clamp(-127.0, 127.0) as i8;
        bytes.push(q as u8);
    }
    QuantizedVec {
        dims: unit_vec.len().min(u16::MAX as usize) as u16,
        scale,
        bytes,
    }
}

/// Reconstructs an f32 approximation from an Int8-quantized vector.
pub fn dequantize_i8(bytes: &[u8], scale: f32) -> Vec<f32> {
    bytes.iter().map(|&b| (b as i8) as f32 * scale).collect()
}

/// Fast pure-Rust Int8 dot-product cosine similarity for two quantized unit vectors.
/// Unrolled 8-way so LLVM auto-vectorizes cleanly to NEON/SSE/AVX2 with zero unsafe code.
#[inline]
pub fn cosine_i8_unit(a_bytes: &[u8], a_scale: f32, b_bytes: &[u8], b_scale: f32) -> f32 {
    let len = a_bytes.len();
    if len == 0 || len != b_bytes.len() {
        return 0.0;
    }
    let mut s0 = 0i32;
    let mut s1 = 0i32;
    let mut s2 = 0i32;
    let mut s3 = 0i32;
    let mut s4 = 0i32;
    let mut s5 = 0i32;
    let mut s6 = 0i32;
    let mut s7 = 0i32;

    let (chunks_a, rem_a) = a_bytes.as_chunks::<8>();
    let (chunks_b, rem_b) = b_bytes.as_chunks::<8>();
    for (ca, cb) in chunks_a.iter().zip(chunks_b.iter()) {
        s0 += (ca[0] as i8) as i32 * (cb[0] as i8) as i32;
        s1 += (ca[1] as i8) as i32 * (cb[1] as i8) as i32;
        s2 += (ca[2] as i8) as i32 * (cb[2] as i8) as i32;
        s3 += (ca[3] as i8) as i32 * (cb[3] as i8) as i32;
        s4 += (ca[4] as i8) as i32 * (cb[4] as i8) as i32;
        s5 += (ca[5] as i8) as i32 * (cb[5] as i8) as i32;
        s6 += (ca[6] as i8) as i32 * (cb[6] as i8) as i32;
        s7 += (ca[7] as i8) as i32 * (cb[7] as i8) as i32;
    }
    let mut dot = s0 + s1 + s2 + s3 + s4 + s5 + s6 + s7;
    for (&x, &y) in rem_a.iter().zip(rem_b.iter()) {
        dot += (x as i8) as i32 * (y as i8) as i32;
    }
    ((dot as f32) * a_scale * b_scale).clamp(-1.0, 1.0)
}
