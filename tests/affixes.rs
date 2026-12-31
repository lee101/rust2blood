use std::{fs, process::Command};

#[test]
fn strips_unicode_affixes_and_respects_lazy_fallback() {
    let src = r#"
        fn decorate(s:&str)->String {
            let mut out = String::from(s);
            out.push_str(" 猫");
            out
        }
        fn literal()->String { String::from("山海") }
        fn word_byte(b:u8)->bool { b.is_ascii_alphanumeric() || b == b'_' }
        fn allowed(name:&str)->bool {
            name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-".contains(&b))
              && name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
              && name.as_bytes().last().is_some_and(u8::is_ascii_alphanumeric)
        }
        fn has_separator(name:&str)->bool { name.bytes().any(|b| matches!(b,b'.' | b'-')) }
        fn high_byte(name:&str)->bool { name.bytes().any(|b| b==b'\xE6') }

        fn native_handoff_name(name: &str) -> &str {
            name.strip_prefix("collaboration.")
                .or_else(|| name.strip_prefix("collaboration__"))
                .unwrap_or(name)
        }
        fn remove_suffix(value:&str) -> &str { value.strip_suffix('海').unwrap_or(value) }
        fn remove_prefix(value:&str) -> &str { value.strip_prefix("山").unwrap_or(value) }
        fn optional_name(name: Option<&str>) -> &str { name.unwrap_or("") }
        fn has_name(name: Option<&str>) -> bool { name.is_some() }
        fn prefixed(name: &str) -> bool { name.strip_prefix("山").is_some() }
        fn empty_prefix(value:&str) -> &str { value.strip_prefix("").unwrap_or("fallback") }
    "#;
    let code = rust2blood::translate_module(&syn::parse_file(src).unwrap(), "fixture").unwrap();
    assert!(code.contains("rust_strip_affix"));
    assert!(code.contains("else { rust_strip_affix"));
    assert!(code.contains("(!(v_name is .None))"));
    assert!(code.contains("(!(rust_strip_affix(v_name, \"山\", true) is .None))"));
    for bad in [
        "s.strip_prefix(test)",
        "s.strip_prefix(|c| c=='a')",
        "s.strip_prefix('x').or_else(|| panic!())",
    ] {
        let parsed = syn::parse_file(&format!("fn bad(s:&str)->Option<&str>{{{bad}}}")).unwrap();
        assert!(rust2blood::translate_module(&parsed, "fixture").is_err());
    }
    if std::env::var_os("R2B_BLOOD_TEST").is_none() {
        return;
    }
    let d = std::env::temp_dir().join(format!("r2b-affix-{}", std::process::id()));
    fs::create_dir(&d).unwrap();
    fs::write(
        d.join("package.blood"),
        r#"Package { name: "fixture", version: "0.1.0" }"#,
    )
    .unwrap();
    fs::write(d.join("main.blood"), code).unwrap();
    fs::write(
        d.join("test.blood"),
        r#"namespace fixture
test "stripping is optional and preserves Unicode boundaries" {
    let source = "start"
    assert decorate(source) == "start 猫"
    assert source == "start"
    assert literal() == "山海"
    assert word_byte(65)
    assert !word_byte(255)
    assert allowed("demo-1.test")
    assert !allowed("")
    assert !allowed("-alpha")
    assert !allowed("demo.")
    assert !allowed("a海b")
    assert !allowed("aBc")
    assert has_separator("a.b")
    assert !has_separator("")
    assert high_byte("海")
    assert native_handoff_name("collaboration.move") == "move"
    assert native_handoff_name("collaboration__海") == "海"
    assert native_handoff_name("collaboration.") == ""
    assert native_handoff_name("other.move") == "other.move"
    assert remove_suffix("山海") == "山"
    assert remove_suffix("山") == "山"
    assert remove_prefix("山海") == "海"
    assert remove_prefix("") == ""
    assert optional_name(.Some("name")) == "name"
    assert optional_name(.None) == ""
    assert has_name(.Some(""))
    assert !has_name(.None)
    assert prefixed("山")
    assert !prefixed("海")
    assert empty_prefix("山海") == "山海"
}
"#,
    )
    .unwrap();
    for verb in ["check", "test"] {
        assert!(
            Command::new("blood")
                .arg(verb)
                .current_dir(&d)
                .status()
                .unwrap()
                .success()
        );
    }
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn rejects_invalid_option_predicates() {
    for bad in ["s.is_some()", "name.is_some(true)", "name.is_some::<u8>()"] {
        let parsed =
            syn::parse_file(&format!("fn bad(s:&str, name:Option<&str>)->bool{{{bad}}}")).unwrap();
        assert!(
            rust2blood::translate_module(&parsed, "fixture").is_err(),
            "{bad}"
        );
    }
}

#[test]
fn rejects_nontext_string_conversions() {
    for value in ["123", "b'X'", "n", "true", "s, s", ""] {
        let parsed = syn::parse_file(&format!(
            "fn bad(n:usize,s:&str)->String{{String::from({value})}}"
        ))
        .unwrap();
        assert!(
            rust2blood::translate_module(&parsed, "fixture").is_err(),
            "{value}"
        );
    }
}
