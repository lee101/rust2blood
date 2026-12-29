//! Model identifier sequences use a versioned binary input layout and stable
//! serialization. Extract the sequence parameters, checking the rest of the ABI.
use quote::ToTokens;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};
use syn::{Expr, File, Item, visit_mut::VisitMut};

type Result<T> = std::result::Result<T, String>;
type Types = BTreeMap<String, String>;

pub fn accepts(deps: &[Value]) -> bool {
    let mut specs = BTreeMap::from([
        ("serde", "^1"),
        ("schemars", "^0.8"),
        ("serde_json", "^1"),
        ("tracing", "^0.1"),
        ("thiserror", "^2"),
        ("blake3", "^1"),
    ]);
    deps.iter().filter(|d| d["kind"] != "dev").all(|d| {
        let Some(name) = d["name"].as_str() else {
            return false;
        };
        let Some(req) = specs.remove(name) else {
            return false;
        };
        d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
            && d["kind"].is_null()
            && d["rename"].is_null()
            && d["target"].is_null()
            && d["optional"] == false
            && d["uses_default_features"] == true
            && d["req"].as_str().is_some_and(|r| {
                r == req || r.strip_prefix(req).is_some_and(|s| s.starts_with('.'))
            })
            && d["features"]
                == if name == "serde" {
                    json!(["rc", "derive"])
                } else {
                    json!([])
                }
    }) && specs.is_empty()
}

#[derive(Default)]
struct Params {
    version: u32,
    group: u64,
    rounds: u8,
    prefix: String,
}
impl VisitMut for Params {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"))
    }
    fn visit_item_const_mut(&mut self, c: &mut syn::ItemConst) {
        syn::visit_mut::visit_item_const_mut(self, c);
        if let Expr::Lit(e) = c.expr.as_mut()
            && let syn::Lit::Int(n) = &mut e.lit
        {
            if c.ident == "VERSION" {
                self.version = n.base10_parse().unwrap_or(0);
                *n = syn::parse_quote!(0)
            }
            if c.ident == "GROUP_SIZE" {
                self.group = n.base10_parse().unwrap_or(0);
                *n = syn::parse_quote!(0)
            }
        }
    }
    fn visit_expr_for_loop_mut(&mut self, f: &mut syn::ExprForLoop) {
        syn::visit_mut::visit_expr_for_loop_mut(self, f);
        if let Expr::Range(r) = f.expr.as_mut()
            && let Some(Expr::Lit(e)) = r.end.as_deref_mut()
            && let syn::Lit::Int(n) = &mut e.lit
        {
            self.rounds = n.base10_parse().unwrap_or(0);
            *n = syn::parse_quote!(0);
        }
    }
    fn visit_impl_item_const_mut(&mut self, c: &mut syn::ImplItemConst) {
        syn::visit_mut::visit_impl_item_const_mut(self, c);
        if c.ident == "PREFIX"
            && let Expr::Lit(e) = &mut c.expr
            && let syn::Lit::Str(v) = &e.lit
        {
            self.prefix = v.value();
            e.lit = syn::parse_quote!("");
        }
    }
}
fn check(mut file: File, expected: &str, params: &mut Params) -> Result<()> {
    let mut shape = syn::parse_file(expected).map_err(|e| e.to_string())?;
    params.visit_file_mut(&mut file);
    Params::default().visit_file_mut(&mut shape);
    if file.into_token_stream().to_string() != shape.into_token_stream().to_string() {
        return Err("unsupported model ID sequence, serialization or bindings".into());
    }
    Ok(())
}
// Preserve Rust declaration order for Serde snapshots, including the
// private tuple members of transparent environment identifiers.
fn record(s: &syn::ItemStruct) -> Result<String> {
    let mut code = format!("pub struct {} {{\n", s.ident);
    for field in &s.fields {
        let name = field
            .ident
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| "value".into());
        let visibility = if matches!(field.vis, syn::Visibility::Public(_)) {
            "pub "
        } else {
            ""
        };
        let rust = field.ty.to_token_stream().to_string().replace(' ', "");
        let ty = match rust.as_str() {
            "String" | "&'staticstr" | "Cow<'static,str>" => "str",
            "u64" | "u32" | "ModelFacingIdGeneratorState" => &rust,
            "Vec<String>" => "Vec<str>",
            _ => return Err(format!("unsupported field type {rust}")),
        };
        code += &format!("    {visibility}{name}: {ty},\n");
    }
    Ok(code + "}")
}

fn emit(files: [File; 3], ns: &str, types: &mut Types) -> Result<String> {
    let mut p = Params::default();
    let mut code = include_str!("model.blood").to_owned();
    for (file, shape) in files.into_iter().zip([
        include_str!("lib.rs.in"),
        include_str!("environment.rs.in"),
        include_str!("bindings.rs.in"),
    ]) {
        for item in &file.items {
            let id = match item {
                Item::Struct(s) => {
                    code = code.replace(&format!("@RECORD_{}@", s.ident), &record(s)?);
                    &s.ident
                }
                Item::Enum(e) => &e.ident,
                Item::Trait(t) => &t.ident,
                _ => continue,
            };
            types.insert(id.to_string(), format!("{ns}.{id}"));
        }
        check(file, shape, &mut p)?;
    }
    if p.version == 0
        || p.group < 2
        || p.rounds == 0
        || p.prefix.is_empty()
        || !p.prefix.bytes().all(|b| b.is_ascii_alphabetic())
    {
        return Err("invalid model ID parameters".into());
    }
    Ok(format!(
        "namespace {ns}\n\n{}",
        code.replace("@VERSION@", &p.version.to_string())
            .replace("@GROUP@", &p.group.to_string())
            .replace("@ROUNDS@", &p.rounds.to_string())
            .replace("@PREFIX@", &p.prefix)
    ))
}
pub fn translate(
    file: File,
    source: &Path,
    dir: &Path,
    target: &crate::target::Target,
    namespace: &str,
    types: &mut Types,
) -> Result<String> {
    let read = |name: &str| -> Result<File> {
        let base = source.parent().ok_or("missing module root")?;
        if base.join(name).join("mod.rs").exists() {
            return Err("ambiguous model ID module".into());
        }
        let path = base.join(format!("{name}.rs"));
        let path = crate::cargo::inside(dir, path.to_str().ok_or("invalid model ID path")?)?;
        let mut file = syn::parse_file(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        target.resolve(&mut file)?;
        Ok(file)
    };
    emit(
        [file, read("environment")?, read("bindings")?],
        namespace,
        types,
    )
}
pub fn pair(file: File, ns: &str, dep: &str, types: &mut Types) -> Result<String> {
    check(file, include_str!("pair.rs.in"), &mut Params::default())?;
    types.insert("EnvironmentNames".into(), format!("{ns}.EnvironmentNames"));
    for name in ["ModelEnvironmentId", "RegisteredEnvironmentId"] {
        types.insert(name.into(), format!("{dep}.{name}"));
    }
    types.insert(
        "EnvironmentIdPair".into(),
        format!("{ns}.EnvironmentIdPair"),
    );
    Ok(format!(
        "namespace {ns}\n\n{}",
        include_str!("pair.blood").replace("@IDS@", dep)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROOT: &str = include_str!("lib.rs.in");
    const ENV: &str = include_str!("environment.rs.in");
    const BINDINGS: &str = include_str!("bindings.rs.in");

    fn lower(root: &str, env: &str, bindings: &str) -> Result<String> {
        emit(
            [root, env, bindings].map(|s| syn::parse_file(s).unwrap()),
            "demo",
            &mut Types::new(),
        )
    }

    #[test]
    fn emits_sequence_parameters_and_environment_prefix() {
        let root = ROOT
            .replace("VERSION: u32 = 1", "VERSION: u32 = 2")
            .replace("1_000", "100")
            .replace("0..4", "0..6");
        let code = lower(&root, &ENV.replace("\"env\"", "\"host\""), BINDINGS).unwrap();
        for required in [
            "state.version != 2",
            "start / 100",
            "0..6",
            "{ \"host\" }",
            "pub keys: Vec<str>",
            "next_ordinal: u64,",
        ] {
            assert!(code.contains(required), "{required}");
        }
    }

    #[test]
    fn rejects_changed_snapshot_and_lookup_behavior() {
        for (from, to) in [
            ("to_le_bytes", "to_be_bytes"),
            ("ordinal.overflowing_add(1)", "ordinal.overflowing_add(2)"),
            ("1_000", "1"),
            ("slot < size", "slot <= size"),
            ("state.version !=", "state.version =="),
            ("0..4", "0..0"),
        ] {
            let changed = ROOT.replace(from, to);
            assert_ne!(changed, ROOT);
            assert!(lower(&changed, ENV, BINDINGS).is_err(), "{from}");
        }
        assert!(lower(ROOT, &ENV.replace("eq_ignore_ascii_case", "eq"), BINDINGS).is_err());
        assert!(lower(ROOT, ENV, &BINDINGS.replace("key.sort_all_objects();", "")).is_err());
    }
    #[test]
    fn pair_reexports_are_bound_to_the_resolved_package() {
        let mut types = Types::new();
        let code = pair(
            syn::parse_file(include_str!("pair.rs.in")).unwrap(),
            "pairs",
            "lib.ids",
            &mut types,
        )
        .unwrap();
        assert_eq!(types["ModelEnvironmentId"], "lib.ids.ModelEnvironmentId");
        assert_eq!(types["EnvironmentIdPair"], "pairs.EnvironmentIdPair");
        assert_eq!(types["EnvironmentNames"], "pairs.EnvironmentNames");
        let changed = include_str!("pair.rs.in")
            .replace("Self::Registered => true", "Self::Registered => false");
        assert!(
            pair(
                syn::parse_file(&changed).unwrap(),
                "pairs",
                "lib.ids",
                &mut types
            )
            .is_err()
        );
        assert!(code.contains("impl lib.ids.ModelIdKind for EnvironmentIdPair"));
    }
}
