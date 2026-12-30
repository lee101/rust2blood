#[test]
fn packed_pixel_masks_preserve_grouping() {
    let source = syn::parse_file(
        "pub fn lanes(a: u32, b: u32) -> u32 { ((a ^ b) & 255) | ((b >> 8) << 16) }",
    )
    .unwrap();
    let blood = rust2blood::translate_module(&source, "pixel").unwrap();
    assert!(
        blood.contains("(((v_a ^ v_b) & 255) | ((v_b >> 8) << 16))"),
        "{blood}"
    );
}
