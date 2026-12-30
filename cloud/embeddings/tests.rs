use super::*;

#[test]
fn int8_quantization_preserves_cosine_fidelity_above_0_999() {
    let emb = LexicalSemanticEmbedder;
    let samples = [
        "double borders on cards in modal dialog",
        "nested outline strokes on dialog panels",
        "sqlite migration alter table index startup crash",
        "quarterly tax filing deadline for accounting",
        "save owner preference as scoped hive rule",
        "never echo raw api token credentials in error logs",
    ];
    let f32s: Vec<Vec<f32>> = samples.iter().map(|s| emb.embed(s)).collect();
    let q8s: Vec<QuantizedVec> = f32s.iter().map(|v| quantize_i8(v)).collect();
    for (v, q) in f32s.iter().zip(q8s.iter()) {
        let recon = dequantize_i8(&q.bytes, q.scale);
        let fid = cosine_f32(v, &recon);
        assert!(fid >= 0.999, "self cosine fidelity {fid} < 0.999");
    }
    for i in 0..samples.len() {
        for j in i..samples.len() {
            let exact = cosine_f32(&f32s[i], &f32s[j]);
            let approx = cosine_i8_unit(&q8s[i].bytes, q8s[i].scale, &q8s[j].bytes, q8s[j].scale);
            assert!(
                (exact - approx).abs() < 0.015,
                "pair ({i},{j}) exact={exact:.4} approx={approx:.4}"
            );
        }
    }
}

#[test]
fn zero_keyword_overlap_paraphrase_scores_far_above_unrelated() {
    let emb = LexicalSemanticEmbedder;
    let a = emb.embed_quantized("double borders on cards");
    let b = emb.embed_quantized("nested outline strokes on modal");
    let u = emb.embed_quantized("quarterly tax filing deadline");
    let sim_ab = cosine_i8_unit(&a.bytes, a.scale, &b.bytes, b.scale);
    let sim_au = cosine_i8_unit(&a.bytes, a.scale, &u.bytes, u.scale);
    assert!(sim_ab > 0.45, "expected high paraphrase similarity, got {sim_ab:.4}");
    assert!(sim_ab > sim_au + 0.35, "expected clear margin: ab={sim_ab:.4} au={sim_au:.4}");
}

#[test]
fn rrf_combines_lexical_and_vector_rankings_cleanly() {
    let lex = vec!["doc_a", "doc_b", "doc_c"];
    let sem = vec!["doc_b", "doc_d", "doc_a"];
    let fused = rrf_fuse(&[(&lex, 1.0), (&sem, 1.0)], 60.0);
    assert_eq!(fused[0].0, "doc_b");
    assert_eq!(fused[1].0, "doc_a");
    assert!(fused.iter().any(|(k, _)| *k == "doc_d"));
}

#[test]
fn strip_details_removes_raw_log_blocks_and_fences() {
    let raw = "Fixed migration order.\n<details><summary>Details</summary>\n```\nraw huge stdout log\n```\n</details>\nVerified green.";
    let clean = strip_details_and_distill(raw, 200);
    assert!(clean.contains("Fixed migration order."));
    assert!(clean.contains("Verified green."));
    assert!(!clean.contains("raw huge stdout"));
}
