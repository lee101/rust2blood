use rust2blood::translate;
fn emit(src: &str) -> Result<String, String> {
    translate(&syn::parse_file(src).unwrap(), &[])
}
#[test]
fn bool_index_cast() {
    let out = emit("fn index(p: usize, inter: bool) -> usize { p * 2 + inter as usize }").unwrap();
    assert!(out.contains("(if v_inter { 1u64 } else { 0u64 })"));
}
#[test]
fn integer_and_constant() {
    assert_eq!(
        emit("const K: usize=4; pub const fn budget(n:usize)->usize{n.saturating_mul(K)}").unwrap(),
        "pub fn budget(v_n: u64) -> u64 {\n    std.u64.saturating_mul(v_n, 4)\n}"
    );
}
#[test]
fn selective_lowering() {
    let f = syn::parse_file("use std::io; fn count(s: &str)->usize{s.len()} async fn task(){}")
        .unwrap();
    assert!(translate(&f, &[]).is_err());
    assert!(translate(&f, &["missing".into()]).is_err());
    assert_eq!(
        translate(&f, &["count".into()]).unwrap(),
        "pub fn count(v_s: str) -> u64 {\n    v_s.len()\n}"
    );
}
#[test]
fn refuses_unsupported() {
    for input in [
        "fn bad()->u64{unknown}",
        "fn f(x:i32)->i32{x}",
        "async fn f()->bool{true}",
        "fn f()->usize{foo!()}",
        "fn f(x:usize)->usize{let x=1;x}",
        "fn f(x:usize)->usize{x.wrapping_mul(4)}",
        "fn f()->usize{4;}",
        "fn f()->usize{1} fn f()->usize{2}",
    ] {
        assert!(emit(input).is_err(), "{input}");
    }
}
#[test]
fn string_result_is_owned() {
    let out = emit("fn choose(x:bool,a:&'static str,b:&'static str)->&'static str{if x{a}else{b}}")
        .unwrap();
    assert!(out.contains("v_a.clone()") && out.contains("v_b.clone()"));
}

#[test]
fn numeric_width_and_ownership() {
    let file = syn::parse_file(
        r#"
        fn signed(a:i64,b:i64)->i64{a.saturating_sub(b).max(0)}
        fn width(a:u16,b:u16)->u16{let x=a.saturating_sub(b);x.saturating_mul(2)}
        fn label(a:usize)->String{a.to_string()}
        fn name(a:String)->Option<String>{Some(a)}
        fn domain(s:&str)->String{s.trim_end_matches('.').to_ascii_lowercase()}
    "#,
    )
    .unwrap();
    let code = rust2blood::translate_module(&file, "sample").unwrap();
    for pattern in [
        "std.i64.saturating_sub",
        "rust_sat_sub16",
        "std.u16.saturating_mul",
        r#""${v_a}""#,
        ".Some(v_a.clone())",
        "std.text.ascii_lower_str",
    ] {
        assert!(code.contains(pattern), "{pattern}");
    }
}

#[test]
fn char_bindings_are_explicit() {
    let src=syn::parse_file("fn letters(c:char)->std::char::ToLowercase{c.to_lowercase()} fn lower(s:&str)->String{s.chars().flat_map(letters).collect()}").unwrap();
    assert!(rust2blood::translate_module(&src, "fixture").is_err());
    assert!(rust2blood::translate_with_char_binding(&src, "fixture", Some("unknown")).is_err());
    let blood = rust2blood::translate_with_char_binding(&src, "fixture", Some("letters")).unwrap();
    assert!(blood.contains("for mapped in letters(ch)"));
    assert!(!blood.contains("fn letters("));
}

#[test]
fn result_validation_and_propagation() {
    let file = syn::parse_file(
        r#"
        fn valid(x:&str)->Result<(),String> {
            if !x.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c,'-'|'_')) {
                return Err("invalid".to_string());
            }
            Ok(())
        }
        fn name(s:&str)->Result<String,String> {
            valid(s)?;
            Ok(s.to_string())
        }
    "#,
    )
    .unwrap();
    let out = rust2blood::translate_module(&file, "demo").unwrap();
    assert!(out.contains("Result<(), str>"));
    assert!(out.contains("return .Err(error)"));
    assert!(out.contains("scalar == 45"));
}

#[test]
fn interpolation_keeps_inner_string_literals() {
    let file = syn::parse_file(r#"fn rename(s:&str)->String {format!("[{}]",s.replace('-',"_"))}"#)
        .unwrap();
    let out = rust2blood::translate_module(&file, "demo").unwrap();
    assert!(out.contains(r#"${v_s.replace("-", "_")}"#));
}

#[test]
fn borrow_local_slices_and_own_returned_strings() {
    let file = syn::parse_file("fn pair(s:&str)->(&str,&str){let a=&s[..1]; let b=&s[1..];(a,b)}")
        .unwrap();
    let out = rust2blood::translate_module(&file, "demo").unwrap();
    assert!(out.contains("let v_a = v_s[0..1]\n"));
    assert!(out.contains("(v_a.clone(), v_b.clone())"));
}
