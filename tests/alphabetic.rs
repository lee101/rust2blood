use rust2blood::translate_module;

const SAMPLE: &str = "fn key(s: &str, n: usize) -> String {
    s.chars().filter(|c| c.is_alphabetic()).take(n).flat_map(char::to_lowercase).collect()
}";

fn compile(src: &str) -> Result<String, String> {
    translate_module(&syn::parse_file(src).unwrap(), "keys")
}

#[test]
fn scalar_budget_is_after_filter_and_before_expansion() {
    for end in ["collect()", "collect::<String>()"] {
        let code = compile(&SAMPLE.replace("collect()", end)).unwrap();
        assert!(code.contains("remaining: u64 = v_n"));
        assert!(code.find("is_alphabetic").unwrap() < code.find("remaining -=").unwrap());
        assert!(code.find("remaining -=").unwrap() < code.find("lower_char").unwrap());
    }
}

#[test]
fn unicode_17_binding_is_opt_in_and_only_emitted_when_used() {
    let file = syn::parse_file(SAMPLE).unwrap();
    let code = rust2blood::translate_unicode17(&file, "keys").unwrap();
    assert!(code.contains("if !rust_unicode17_alpha(ch)"));
    assert_eq!(code.matches("priv fn rust_unicode17_alpha").count(), 1);
    assert!(!compile(SAMPLE).unwrap().contains("rust_unicode17_alpha"));
    let other = syn::parse_file("fn n() -> usize { 5 }").unwrap();
    assert!(
        !rust2blood::translate_unicode17(&other, "keys")
            .unwrap()
            .contains("rust_unicode17_alpha")
    );
}

#[test]
fn other_predicates_and_collectors_do_not_silently_match() {
    for (old, new) in [
        ("is_alphabetic", "is_numeric"),
        ("|c| c", "|c| x"),
        ("char::to_lowercase", "char::to_uppercase"),
        ("collect()", "collect::<Vec<char>>()"),
        ("take(n)", "skip(n)"),
    ] {
        assert!(compile(&SAMPLE.replace(old, new)).is_err(), "{new}");
    }
}
