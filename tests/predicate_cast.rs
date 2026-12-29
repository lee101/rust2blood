use rust2blood::{translate, translate_module};

#[test]
fn local_negated_predicate_is_a_number_only_after_the_cast() {
    let file = syn::parse_file(
        "pub fn flag(enabled: bool) -> usize { let disabled = !enabled; disabled as usize }",
    )
    .unwrap();
    let code = translate(&file, &[]).unwrap();
    assert!(code.contains("let v_disabled = !v_enabled"), "{code}");
    assert!(
        code.contains("if v_disabled { 1u64 } else { 0u64 }"),
        "{code}"
    );
}

#[test]
fn comparison_result_is_not_the_operand_type() {
    let file = syn::parse_file(
        "pub fn flag(x: usize, y: usize) -> usize { ((x < y) || (y == 0)) as usize }",
    )
    .unwrap();
    for code in [
        translate(&file, &[]).unwrap(),
        translate_module(&file, "flags").unwrap(),
    ] {
        assert!(
            code.contains("if ((v_x < v_y) || (v_y == 0)) { 1u64 } else { 0u64 }"),
            "{code}"
        );
    }
}

#[test]
fn boolean_and_integer_casts_stay_distinct() {
    let file =
        syn::parse_file("pub fn flag(x: u8) -> u64 { (x != 0) as u64 + x as u64 + true as u64 }")
            .unwrap();
    let code = translate_module(&file, "flags").unwrap();
    assert!(
        code.contains("if (v_x != 0) { 1u64 } else { 0u64 }"),
        "{code}"
    );
    assert!(code.contains("(v_x).to_u64()"), "{code}");
    assert!(code.contains("if true { 1u64 } else { 0u64 }"), "{code}");
}
