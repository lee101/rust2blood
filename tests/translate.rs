use rust2blood::translate;
fn emit(src: &str) -> Result<String, String> {
    translate(&syn::parse_file(src).unwrap(), &[])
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
