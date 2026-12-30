#[test]
fn preserves_single_precision_channel_math() {
    let source = syn::parse_file(
        "pub fn over(src: f32, dst: f32, a: f32) -> f32 { src * a + dst * (1.0 - a) }",
    )
    .unwrap();
    let blood = rust2blood::translate_module(&source, "channel").unwrap();
    assert!(blood.contains("pub fn over(v_src: f32, v_dst: f32, v_a: f32) -> f32"));
    assert!(!blood.contains("f64"));
}
