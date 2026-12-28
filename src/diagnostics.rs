//! Lower static gauges into handles in a process-owned Blood registry.
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use syn::{File, visit_mut::VisitMut};

pub fn accepts(entries: &[Value]) -> bool {
    let mut active = entries.iter().filter(|d| d["kind"] != "dev");
    let Some(d) = active.next() else { return false };
    active.next().is_none()
        && d["name"] == "libc"
        && d["req"] == "^0.2.182"
        && d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
        && d["kind"].is_null()
        && d["target"].is_null()
        && d["rename"].is_null()
        && d["uses_default_features"] == true
        && d["optional"] == false
        && d["features"].as_array().is_some_and(Vec::is_empty)
}

struct StripDocs;
impl VisitMut for StripDocs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
}
pub fn translate(mut file: File, ns: &str, target: &Target) -> Result<String, String> {
    let mut expected =
        syn::parse_file(include_str!("diagnostics.rs.in")).map_err(|e| e.to_string())?;
    target.resolve(&mut expected)?;
    StripDocs.visit_file_mut(&mut file);
    if file.to_token_stream().to_string() != expected.to_token_stream().to_string() {
        return Err("unsupported gauge or process snapshot implementation".into());
    }
    Ok(format!(
        "namespace {ns}\n\n{}",
        include_str!("diagnostics.blood")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_active_platform_and_guard_behavior() {
        let template = include_str!("diagnostics.rs.in");
        for os in ["linux", "macos", "windows", "freebsd"] {
            let target = Target::parse(&format!(
                "target_pointer_width=\"64\"\ntarget_arch=\"aarch64\"\ntarget_os=\"{os}\""
            ))
            .unwrap();
            let compile = |text: &str| {
                let mut file = syn::parse_file(text).unwrap();
                target.resolve(&mut file).unwrap();
                translate(file, "metrics", &target)
            };
            assert!(
                compile(template)
                    .unwrap()
                    .contains("pub linear struct GaugeGuard")
            );
            for (from, to) in [
                ("saturating_sub(1)", "wrapping_sub(1)"),
                ("self.gauge.decrement()", "self.gauge.increment()"),
                ("fetch_add(1,", "fetch_add(2,"),
                ("sort_unstable_by_key", "sort_by_key"),
            ] {
                assert!(
                    compile(&template.replace(from, to)).is_err(),
                    "{os}: {from}"
                );
            }
            let changed = template.replace("usage.ri_phys_footprint", "usage.ri_resident_size");
            assert_eq!(compile(&changed).is_err(), os == "macos");
        }
    }
}
