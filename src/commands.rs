//! Command identity and visibility only. Payload parsers are separate passes.
use heck::ToKebabCase;
use std::collections::BTreeSet;
use syn::{Item, LitBool, LitStr, Path, Token, punctuated::Punctuated};

pub fn generate(file: &syn::File, ns: &str, name: &str) -> Result<String, String> {
    let mut enums = file.items.iter().filter_map(|item| match item {
        Item::Enum(e) if e.ident == name => Some(e),
        _ => None,
    });
    let e = enums.next().ok_or("unknown command enum")?;
    if enums.next().is_some() || !e.generics.params.is_empty() || e.variants.is_empty() {
        return Err("ambiguous command enum".into());
    }
    let mut derived = false;
    for a in &e.attrs {
        if a.path().is_ident("doc") {
            continue;
        }
        if !a.path().is_ident("derive") {
            return Err("unsupported command enum attribute".into());
        }
        let derives = a
            .parse_args_with(Punctuated::<Path, Token![,]>::parse_terminated)
            .map_err(|e| e.to_string())?;
        derived |= derives
            .iter()
            .any(|p| p.segments.last().is_some_and(|s| s.ident == "Subcommand"));
    }
    if !derived {
        return Err("expected clap Subcommand derive".into());
    }
    let mut seen = BTreeSet::new();
    let mut defs = String::new();
    let mut arms = String::new();
    let mut list = String::new();
    for v in &e.variants {
        let id = v.ident.to_string();
        if !crate::ident(&id) || v.discriminant.is_some() {
            return Err("invalid command variant".into());
        }
        let mut command = id.to_kebab_case();
        let mut aliases = vec![];
        let mut hidden = false;
        let mut guards = vec![];
        for a in &v.attrs {
            if a.path().is_ident("doc") {
                continue;
            }
            if a.path().is_ident("cfg") {
                let mut targets = vec![];
                a.parse_nested_meta(|m| {
                    if !m.path.is_ident("any") {
                        return Err(m.error("expected any(target_os...)"));
                    }
                    m.parse_nested_meta(|t| {
                        if !t.path.is_ident("target_os") {
                            return Err(t.error("expected target_os"));
                        }
                        let os = match t.value()?.parse::<LitStr>()?.value().as_str() {
                            "macos" => "MacOs",
                            "linux" => "Linux",
                            "windows" => "Windows",
                            _ => return Err(t.error("unsupported platform")),
                        };
                        targets.push(format!("std.os.target() is .{os}"));
                        Ok(())
                    })
                })
                .map_err(|e| e.to_string())?;
                if targets.is_empty() {
                    return Err("empty target condition".into());
                }
                guards.push(format!("({})", targets.join(" || ")));
                continue;
            }
            if !a.path().is_ident("command") && !a.path().is_ident("clap") {
                return Err("unsupported variant attribute".into());
            }
            a.parse_nested_meta(|m| {
                if m.path.is_ident("hide") {
                    hidden = m.value()?.parse::<LitBool>()?.value
                } else if m.path.is_ident("name") {
                    command = m.value()?.parse::<LitStr>()?.value()
                } else if m.path.is_ident("alias") || m.path.is_ident("visible_alias") {
                    aliases.push(m.value()?.parse::<LitStr>()?.value())
                } else {
                    return Err(m.error("unknown command option"));
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        }
        defs += &format!("    V{id},\n");
        let guard = guards.join(" && ");
        let mut result = format!(".Some(Command.V{id})");
        if !guard.is_empty() {
            result = format!("if {guard} {{ {result} }} else {{ .None }}")
        }
        for key in std::iter::once(&command).chain(&aliases) {
            if key.is_empty()
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                || !seen.insert(key.clone())
            {
                return Err("invalid or duplicate command".into());
            }
            arms += &format!("        \"{key}\" => {result},\n");
        }
        if !hidden {
            let push = format!("names.push(\"{command}\")");
            if guard.is_empty() {
                list += &format!("    {push}\n")
            } else {
                list += &format!("    if {guard} {{ {push} }}\n")
            }
        }
    }
    Ok(format!(
        "namespace {ns}\n\n@derive(Copy)\npub enum Command {{\n{defs}}}\n\npub fn lookup(key: str) -> Option<Command> {{\n    match key {{\n{arms}        _ => .None,\n    }}\n}}\n\npub fn visible() -> Vec<str> {{\n    let names = Vec.new<str>()\n{list}    move names\n}}"
    ))
}

#[test]
fn aliases_and_visibility() {
    let parse = |items: &str| {
        generate(
            &syn::parse_file(&format!(
                "#[derive(clap::Subcommand)] enum Cli {{ {items} }}"
            ))
            .unwrap(),
            "demo",
            "Cli",
        )
    };
    let code =
        parse(r#"#[clap(visible_alias="e")] Exec(String), #[command(hide=true)] HTTPServer"#)
            .unwrap();
    assert!(
        code.contains("\"e\" => .Some(Command.VExec)")
            && code.contains("\"http-server\" =>")
            && !code.contains("push(\"http-server\")")
    );
    for bad in [
        r#"#[clap(alias="b")] A,B"#,
        "#[cfg(test)] A",
        "#[command(flatten)] A",
        r#"#[clap(name="$a")] A"#,
    ] {
        assert!(parse(bad).is_err())
    }
}
