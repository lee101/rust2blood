//! Explicit target configuration for production module translation.
//! Unknown build-script flags and Cargo features cannot be inferred from rustc.
use std::collections::BTreeSet;
use syn::fold::Fold;
use syn::{Attribute, Expr, Item, Lit, Meta, Token, punctuated::Punctuated};

#[derive(Clone, Default)]
pub struct Target(BTreeSet<(String, Option<String>)>);
fn atom(meta: &Meta) -> Result<(String, Option<String>), String> {
    let name = meta
        .path()
        .get_ident()
        .ok_or("expected cfg name")?
        .to_string();
    match meta {
        Meta::Path(_) => Ok((name, None)),
        Meta::NameValue(m)
            if let Expr::Lit(e) = &m.value
                && let Lit::Str(s) = &e.lit =>
        {
            Ok((name, Some(s.value())))
        }
        _ => Err("invalid cfg atom".into()),
    }
}
// Specialize only expression-only branches. Keeping blocks containing
// statements intact preserves scopes, bindings and destruction order.
struct TargetExpressions<'a>(&'a Target);
impl Fold for TargetExpressions<'_> {
    fn fold_expr(&mut self, expr: Expr) -> Expr {
        if let Expr::If(branch) = &expr
            && branch.attrs.is_empty()
            && let Some(active) = self.0.cfg_value(&branch.cond)
            && let Some((_, otherwise)) = &branch.else_branch
            && let Expr::Block(other) = otherwise.as_ref()
            && other.attrs.is_empty()
            && other.label.is_none()
        {
            let selected = if active {
                &branch.then_branch
            } else {
                &other.block
            };
            if let [syn::Stmt::Expr(value, None)] = selected.stmts.as_slice() {
                return self.fold_expr(value.clone());
            }
        }
        if let Some(active) = self.0.cfg_value(&expr) {
            return syn::parse_quote!(#active);
        }
        syn::fold::fold_expr(self, expr)
    }
}
impl Target {
    fn cfg_value(&self, expr: &Expr) -> Option<bool> {
        let Expr::Macro(m) = expr else { return None };
        if !m.attrs.is_empty() || !m.mac.path.is_ident("cfg") {
            return None;
        }
        // Keep unresolved macros intact so lowering refuses dependent functions.
        self.matches(&m.mac.parse_body().ok()?).ok()
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let mut target = Self::default();
        for line in text.lines().filter(|s| !s.trim().is_empty()) {
            target.0.insert(atom(
                &syn::parse_str(line).map_err(|e| format!("invalid target line {line}: {e}"))?,
            )?);
        }
        for key in ["target_arch", "target_os", "target_pointer_width"] {
            if target
                .0
                .iter()
                .filter(|(n, v)| n == key && v.is_some())
                .count()
                != 1
            {
                return Err(format!("expected exactly one {key}"));
            }
        }
        if !target
            .0
            .contains(&("target_pointer_width".into(), Some("64".into())))
            || target.0.contains(&("test".into(), None))
        {
            return Err("expected a production 64-bit target".into());
        }
        Ok(target)
    }
    fn matches(&self, m: &Meta) -> Result<bool, String> {
        if let Meta::List(list) = m {
            let args = list
                .parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
                .map_err(|e| e.to_string())?;
            let values = args
                .iter()
                .map(|arg| self.matches(arg))
                .collect::<Result<Vec<_>, _>>()?;
            if list.path.is_ident("all") {
                return Ok(values.iter().all(|v| *v));
            }
            if list.path.is_ident("any") {
                return Ok(values.iter().any(|v| *v));
            }
            if list.path.is_ident("not") && values.len() == 1 {
                return Ok(!values[0]);
            }
            return Err("unsupported cfg predicate".into());
        }
        let key = atom(m)?;
        if self.0.contains(&key) {
            return Ok(true);
        }
        match key.0.as_str() {
            "unix"
            | "windows"
            | "debug_assertions"
            | "test"
            | "panic"
            | "target_abi"
            | "target_arch"
            | "target_endian"
            | "target_env"
            | "target_family"
            | "target_feature"
            | "target_has_atomic"
            | "target_os"
            | "target_pointer_width"
            | "target_vendor" => Ok(false),
            name => Err(format!("unresolved cfg {name}")),
        }
    }
    pub fn dependency(&self, condition: &str, host: &str) -> Result<bool, String> {
        if let Some(inner) = condition
            .strip_prefix("cfg(")
            .and_then(|s| s.strip_suffix(')'))
        {
            return self.matches(
                &syn::parse_str(inner).map_err(|e| format!("invalid dependency cfg: {e}"))?,
            );
        }
        if condition.is_empty()
            || !condition
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return Err(format!("unsupported dependency target {condition}"));
        }
        Ok(condition == host)
    }
    fn keep(&self, attrs: &mut Vec<Attribute>) -> Result<bool, String> {
        let mut keep = true;
        for attr in attrs.iter().filter(|a| a.path().is_ident("cfg")) {
            keep &= self.matches(&attr.parse_args().map_err(|e| e.to_string())?)?;
        }
        attrs.retain(|a| !a.path().is_ident("cfg"));
        Ok(keep)
    }
    fn resolve_statements(&self, block: &mut syn::Block) -> Result<(), String> {
        let mut stmts = Vec::new();
        for mut stmt in std::mem::take(&mut block.stmts) {
            let attrs = match &mut stmt {
                syn::Stmt::Local(x) => Some(&mut x.attrs),
                syn::Stmt::Expr(syn::Expr::Block(x), _) => Some(&mut x.attrs),
                syn::Stmt::Expr(syn::Expr::Call(x), _) => Some(&mut x.attrs),
                syn::Stmt::Expr(syn::Expr::ForLoop(x), _) => Some(&mut x.attrs),
                syn::Stmt::Expr(syn::Expr::Loop(x), _) => Some(&mut x.attrs),
                syn::Stmt::Expr(syn::Expr::While(x), _) => Some(&mut x.attrs),
                syn::Stmt::Expr(syn::Expr::If(x), _) => Some(&mut x.attrs),
                syn::Stmt::Expr(syn::Expr::Match(x), _) => Some(&mut x.attrs),
                syn::Stmt::Expr(syn::Expr::Return(x), _) => Some(&mut x.attrs),
                syn::Stmt::Macro(x) => Some(&mut x.attrs),
                _ => None,
            };
            if let Some(attrs) = attrs
                && !self.keep(attrs)?
            {
                continue;
            }
            stmts.push(stmt)
        }
        block.stmts = stmts
            .into_iter()
            .map(|stmt| TargetExpressions(self).fold_stmt(stmt))
            .collect();
        Ok(())
    }
    pub fn resolve(&self, file: &mut syn::File) -> Result<(), String> {
        if !self.keep(&mut file.attrs)? {
            file.items.clear();
            return Ok(());
        }
        let mut active = Vec::new();
        for mut item in std::mem::take(&mut file.items) {
            let attrs = match &mut item {
                Item::Const(x) => &mut x.attrs,
                Item::Enum(x) => &mut x.attrs,
                Item::ExternCrate(x) => &mut x.attrs,
                Item::Fn(x) => &mut x.attrs,
                Item::ForeignMod(x) => &mut x.attrs,
                Item::Impl(x) => &mut x.attrs,
                Item::Macro(x) => &mut x.attrs,
                Item::Mod(x) => &mut x.attrs,
                Item::Static(x) => &mut x.attrs,
                Item::Struct(x) => &mut x.attrs,
                Item::Trait(x) => &mut x.attrs,
                Item::TraitAlias(x) => &mut x.attrs,
                Item::Type(x) => &mut x.attrs,
                Item::Union(x) => &mut x.attrs,
                Item::Use(x) => &mut x.attrs,
                _ => return Err("unrecognized item".into()),
            };
            if self.keep(attrs)? {
                if let Item::Const(c) = &mut item {
                    *c.expr = TargetExpressions(self).fold_expr(*c.expr.clone());
                }
                if let Item::Fn(function) = &mut item {
                    self.resolve_statements(&mut function.block)?;
                }
                if let Item::Impl(implementation) = &mut item {
                    let mut members = vec![];
                    for mut member in std::mem::take(&mut implementation.items) {
                        let attrs = match &mut member {
                            syn::ImplItem::Fn(x) => &mut x.attrs,
                            syn::ImplItem::Const(x) => &mut x.attrs,
                            syn::ImplItem::Type(x) => &mut x.attrs,
                            syn::ImplItem::Macro(x) => &mut x.attrs,
                            _ => return Err("unrecognized implementation item".into()),
                        };
                        if !self.keep(attrs)? {
                            continue;
                        }
                        if let syn::ImplItem::Const(c) = &mut member {
                            c.expr = TargetExpressions(self).fold_expr(c.expr.clone());
                        }
                        if let syn::ImplItem::Fn(method) = &mut member {
                            self.resolve_statements(&mut method.block)?;
                        }
                        members.push(member);
                    }
                    implementation.items = members;
                }
                active.push(item)
            }
        }
        file.items = active;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const LINUX: &str =
        "unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"";
    #[test]
    fn filters_inherent_methods_and_method_statements() {
        let mut file=syn::parse_file("impl X { #[cfg(windows)] fn f(){} #[cfg(unix)] fn f(){ #[cfg(test)] panic!(); #[cfg(unix)] return; } }").unwrap();
        Target::parse(LINUX).unwrap().resolve(&mut file).unwrap();
        assert_eq!(
            quote::quote!(#file).to_string(),
            quote::quote!(impl X {fn f(){return;}}).to_string()
        );
        let mut unsupported =
            syn::parse_file("impl X { #[cfg(feature=\"missing\")] fn f(){} }").unwrap();
        assert!(
            Target::parse(LINUX)
                .unwrap()
                .resolve(&mut unsupported)
                .is_err()
        );
    }
    #[test]
    fn filters_target_specific_control_flow() {
        let mut file: syn::File = syn::parse_quote! {
            fn migrate() {
                #[cfg(unix)] for file in sources { link(file); }
                #[cfg(windows)] for file in sources { copy(file); }
                #[cfg(windows)] while retry() { wait(); }
                #[cfg(windows)] if alternate() { stop(); }
            }
        };
        Target::parse(LINUX).unwrap().resolve(&mut file).unwrap();
        assert_eq!(
            quote::quote!(#file).to_string(),
            quote::quote!(
                fn migrate() {
                    for file in sources {
                        link(file);
                    }
                }
            )
            .to_string()
        );
    }
    #[test]
    fn resolves_cfg_in_constants_without_evaluating_unknown_features() {
        let mut file = syn::parse_quote! {
            const TOOL: &str = if cfg!(windows) { "tool.exe" } else { "tool" };
            impl App {
                const POSIX: bool = cfg!(unix);
                const UNKNOWN: bool = cfg!(feature="other");
            }
        };
        Target::parse(LINUX).unwrap().resolve(&mut file).unwrap();
        let source = quote::quote!(#file).to_string();
        assert!(
            !source.contains("tool.exe") && source.contains("true") && source.contains("feature")
        );
    }
    #[test]
    fn selects_cfg_expressions_from_explicit_target() {
        let input = r#"fn same(a: &str,b: &str)->bool {
            if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
        }
        fn portable()->bool { cfg!(all(unix,not(windows))) }"#;
        let mut file = syn::parse_file(input).unwrap();
        Target::parse(LINUX).unwrap().resolve(&mut file).unwrap();
        let code = rust2blood::translate_module(&file, "demo").unwrap();
        assert!(code.contains("==") && code.contains("true"));
        let mut file = syn::parse_file(input).unwrap();
        Target::parse(&LINUX.replace("unix", "windows").replace("linux", "windows"))
            .unwrap()
            .resolve(&mut file)
            .unwrap();
        let source = quote::quote!(#file).to_string();
        assert!(source.contains("eq_ignore_ascii_case") && source.contains("false"));
        let mut file = syn::parse_file(r#"fn unknown()->bool { cfg!(feature="other") }"#).unwrap();
        Target::parse(LINUX).unwrap().resolve(&mut file).unwrap();
        assert!(rust2blood::translate_module(&file, "demo").is_err());
    }
    #[test]
    fn selects_one_definition() {
        let target = Target::parse(LINUX).unwrap();
        let mut file = syn::parse_file(
            r#"
            #[cfg(all(unix,not(test),any(windows,target_os="linux")))] fn label()->bool{true}
            #[cfg(not(unix))] fn label()->bool{false}
            #[cfg(test)] mod different_tests;
        "#,
        )
        .unwrap();
        target.resolve(&mut file).unwrap();
        assert_eq!(file.items.len(), 1);
        assert!(
            rust2blood::translate_module(&file, "demo")
                .unwrap()
                .contains("true")
        );
    }
    #[test]
    fn does_not_guess_cargo_flags() {
        let target = Target::parse(LINUX).unwrap();
        for flag in ["feature=\"abc\"", "custom", "not(unix,test)"] {
            let mut file = syn::parse_file(&format!("#[cfg({flag})] fn foo(){{}}")).unwrap();
            assert!(target.resolve(&mut file).is_err())
        }
        assert!(Target::parse("").is_err());
    }
}

#[test]
fn dependency_platform_conditions() {
    let t = Target::parse(
        "target_arch=\"x86_64\"\ntarget_os=\"linux\"\ntarget_pointer_width=\"64\"\nunix",
    )
    .unwrap();
    let active = |p: &str| t.dependency(p, "x86_64-unknown-linux-gnu");
    assert_eq!(active(r#"cfg(all(unix,not(target_os="macos")))"#), Ok(true));
    assert_eq!(active("cfg(windows)"), Ok(false));
    assert_eq!(active("x86_64-unknown-linux-gnu"), Ok(true));
    assert_eq!(active("aarch64-unknown-linux-musl"), Ok(false));
    assert!(active("cfg(unknown)").is_err());
}
