//! Terminal Mermaid: closed source contract, standalone Blood renderer.
use super::{context_ids::parse, inside};
use quote::ToTokens;
use serde_json::Value;
use std::{fmt::Write, fs, path::Path, sync::LazyLock};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const SOURCES: &[(&str, &str)] = &[
    ("lib.rs", include_str!("mermaid/lib.rs.in")),
    ("draw.rs", include_str!("mermaid/draw.rs.in")),
    ("output.rs", include_str!("mermaid/output.rs.in")),
    ("parse.rs", include_str!("mermaid/parse.rs.in")),
    ("relations.rs", include_str!("mermaid/relations.rs.in")),
    ("sequence.rs", include_str!("mermaid/sequence.rs.in")),
    ("state.rs", include_str!("mermaid/state.rs.in")),
    ("syntax.rs", include_str!("mermaid/syntax.rs.in")),
];

fn check(name: &str, text: &str, expected: &str) -> Result<(), String> {
    if parse(text)?.into_token_stream().to_string()
        != parse(expected)?.into_token_stream().to_string()
    {
        return Err(format!("unsupported Mermaid implementation in {name}"));
    }
    Ok(())
}

// Run starts encoded as six hex digits and one class nibble. Controls and
// zero-width characters are both rejected. The two high bits flag scalars
// participating in lam-alef and emoji modifier pairs, respectively.
fn class(c: char) -> u8 {
    let w = c.width().unwrap_or(0);
    if w == 0 {
        return 0;
    }
    let mut buf = [0; 8];
    let pair_width = |a: char, b: char, buf: &mut [u8; 8]| {
        let n = a.encode_utf8(buf).len();
        let end = n + b.encode_utf8(&mut buf[n..]).len();
        std::str::from_utf8(&buf[..end]).unwrap().width()
    };
    let alef = ('\u{622}'..='\u{882}').contains(&c) && pair_width('ل', c, &mut buf) < w + 1;
    let modifier_base =
        ('\u{261d}'..='\u{1faff}').contains(&c) && pair_width(c, '🏻', &mut buf) < w + 2;
    w as u8 | (alef as u8) << 2 | (modifier_base as u8) << 3
}

static WIDTHS: LazyLock<String> = LazyLock::new(|| {
    let mut table = String::new();
    let mut previous = None;
    for c in '\0'..=char::MAX {
        let value = class(c);
        if previous != Some(value) {
            write!(table, "{:06x}{value:x}", c as u32).unwrap();
            previous = Some(value);
        }
    }
    table
});

fn dependencies(entries: &[Value]) -> bool {
    let mut prod = entries.iter().filter(|d| d["kind"] != "dev");
    let Some(d) = prod.next() else { return false };
    prod.next().is_none()
        && d["name"] == "unicode-width"
        && d["req"] == "^0.2"
        && d["kind"].is_null()
        && d["rename"].is_null()
        && d["target"].is_null()
        && d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
        && d["optional"] == false
        && d["uses_default_features"] == true
        && d["features"] == serde_json::json!([])
}

pub fn translate(source: &Path, ns: &str, entries: &[Value]) -> Result<String, String> {
    if !dependencies(entries) || !source.ends_with("lib.rs") {
        return Err("unsupported Mermaid target or width dependency".into());
    }
    let dir = source.parent().ok_or("missing Mermaid source directory")?;
    for &(name, expected) in SOURCES {
        let path = inside(
            dir,
            dir.join(name)
                .to_str()
                .ok_or("invalid Mermaid source path")?,
        )?;
        check(
            name,
            &fs::read_to_string(path).map_err(|e| e.to_string())?,
            expected,
        )?;
    }
    let body = include_str!("mermaid/render.blood").replace("@WIDTHS@", &WIDTHS);
    Ok(format!("namespace {ns}\n\n{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_limits_and_all_renderer_modules() {
        for &(name, text) in SOURCES {
            check(name, text, text).unwrap();
            assert!(check(name, &format!("{text}\nfn drift() {{}}"), text).is_err());
        }
    }
    #[test]
    fn requires_reviewed_width_dependency() {
        let dep = serde_json::json!({
            "name":"unicode-width", "req":"^0.2", "optional":false,
            "source":"registry+https://github.com/rust-lang/crates.io-index",
            "uses_default_features":true, "features":[]
        });
        assert!(dependencies(std::slice::from_ref(&dep)));
        assert!(!dependencies(&[]));
        assert!(!dependencies(&[dep.clone(), dep.clone()]));
        for key in ["req", "source", "target", "rename", "features"] {
            let mut changed = dep.clone();
            changed[key] = "changed".into();
            assert!(!dependencies(&[changed]), "{key}");
        }
    }

    #[test]
    fn width_classes_preserve_non_additive_pairs() {
        assert_eq!(class('猫'), 2);
        assert_eq!(class('ا'), 5);
        assert_eq!(class('👍'), 10);
        assert_eq!(class('\u{301}'), 0);
        assert_eq!(class('\u{17d8}'), 3);
    }
}
