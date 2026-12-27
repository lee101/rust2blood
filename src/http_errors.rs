//! Project the error data and the two transport classifiers as one unit.
//! Keep upstream field shapes and predicates checked before erasing external
//! error owners to their transport boundary data. Never derive Show on secrets.
use quote::ToTokens;
use std::{fs, path::Path};
use syn::{File, ImplItem, Item, Type, visit_mut::VisitMut};

const MODEL: &str = include_str!("http_errors.rs.in");
struct StripDocs;
impl VisitMut for StripDocs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
}
fn parse(src: &str) -> Result<File, String> {
    let mut f = syn::parse_file(src).map_err(|e| e.to_string())?;
    StripDocs.visit_file_mut(&mut f);
    Ok(f)
}

fn project(out: &mut File, file: File, owner: &str, methods: &[&str]) {
    for item in file.items {
        match item {
            Item::Enum(e) if e.ident == owner => out.items.push(Item::Enum(e)),
            Item::Impl(mut block)
                if block.trait_.is_none()
                    && matches!(&*block.self_ty,Type::Path(p) if p.path.is_ident(owner)) =>
            {
                block.items.retain(
                    |i| matches!(i,ImplItem::Fn(f) if methods.iter().any(|n| f.sig.ident == *n)),
                );
                if !block.items.is_empty() {
                    out.items.push(Item::Impl(block));
                }
            }
            _ => {}
        }
    }
}

fn ty(t: &Type, parent: &str) -> Result<String, String> {
    let key = t.to_token_stream().to_string().replace(' ', "");
    let (optional, base) = match key
        .strip_prefix("Option<")
        .and_then(|s| s.strip_suffix('>'))
    {
        Some(inner) => (true, inner),
        None => (false, key.as_str()),
    };
    let name = match base {
        "String" | "RouteAwareClientPoolError" => "str".into(),
        "StatusCode" | "usize" => "u64".into(),
        "reqwest::Error" => "RequestFailure".into(),
        "HttpError" => "RouteAwareRequestError".into(),
        "HeaderMap" => format!("{parent}.request_ids.CodexHeaderMap"),
        "NetworkPolicyDenied" | "crate::NetworkPolicyDenied" => {
            format!("{parent}.network_policy.NetworkPolicyDenied")
        }
        "RetryAfter" => format!("{parent}.retry_after.RetryAfter"),
        _ => return Err(format!("unsupported HTTP error field {key}")),
    };
    Ok(if optional {
        format!("Option<{name}>")
    } else {
        name
    })
}

// Only literal unit errors and the numeric byte bound are safe to display
// directly. Other thiserror attributes may reference a URL, message or body.
fn normalize(mut file: File) -> Result<(File, String), String> {
    let mut arms = String::new();
    for item in &mut file.items {
        let Item::Enum(e) = item else { continue };
        if e.ident != "TransportError" {
            continue;
        }
        for v in &mut e.variants {
            let limit = v.ident == "ResponseTooLarge";
            if !limit && !matches!(v.fields, syn::Fields::Unit) {
                continue;
            }
            let [attr] = v.attrs.as_mut_slice() else {
                return Err("expected one error format".into());
            };
            if !attr.path().is_ident("error") {
                return Err("expected thiserror format".into());
            }
            let text = attr
                .parse_args::<syn::LitStr>()
                .map_err(|e| e.to_string())?
                .value();
            let literal = text.replace("{max_bytes}", "");
            if text.is_empty()
                || text.matches("{max_bytes}").count() != usize::from(limit)
                || !literal
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" .,:_-".contains(&b))
            {
                return Err("unsupported HTTP error format".into());
            }
            let pat = if limit { " { max_bytes: limit }" } else { "" };
            let message = text.replace("{max_bytes}", "${limit}");
            arms.push_str(&format!("        .{}{pat} => {message:?},\n", v.ident));
            *attr = syn::parse_quote!(#[error("checked")]);
        }
    }
    Ok((file, arms))
}

fn emit(f: File, ns: &str) -> Result<String, String> {
    let (parent, _) = ns
        .rsplit_once('.')
        .ok_or("HTTP errors require a parent namespace")?;
    let (f, arms) = normalize(f)?;
    if f.to_token_stream().to_string() != normalize(parse(MODEL)?)?.0.to_token_stream().to_string()
    {
        return Err(
            "unsupported HTTP error layout, URL stripping, classification or retry accessor".into(),
        );
    }
    let mut out = format!("namespace {ns}\n\n");
    for item in f.items {
        let Item::Enum(e) = item else { continue };
        out.push_str(&format!("pub enum {} {{\n", e.ident));
        for variant in e.variants {
            out.push_str(&format!("    {}", variant.ident));
            let fields = variant
                .fields
                .iter()
                .map(|field| {
                    let t = ty(&field.ty, parent)?;
                    Ok(match &field.ident {
                        Some(name) => format!("{name}: {t}"),
                        None => t,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?
                .join(", ");
            match variant.fields {
                syn::Fields::Named(_) => out.push_str(&format!(" {{ {fields} }}")),
                syn::Fields::Unnamed(_) => out.push_str(&format!("({fields})")),
                syn::Fields::Unit => {}
            }
            out.push_str(",\n");
        }
        out.push_str("}\n\n");
    }
    out.push_str(
        &include_str!("http_errors.blood")
            .replace("@PARENT@", parent)
            .replace("@SAFE_ARMS@", arms.trim_end()),
    );
    Ok(out)
}

pub fn translate(root: &Path, ns: &str) -> Result<String, String> {
    let read = |file: &str| {
        parse(&fs::read_to_string(root.join(file)).map_err(|e| format!("{file}: {e}"))?)
    };
    let mut out = read("error.rs")?;
    let client = read("client.rs")?;
    let aliases: Vec<_> = client
        .items
        .iter()
        .filter(|i| matches!(i,Item::Type(t) if t.ident=="HttpError"))
        .collect();
    if !matches!(aliases.as_slice(),[a] if a.to_token_stream().to_string() == quote::quote!(pub type HttpError = crate::RouteAwareRequestError;).to_string())
    {
        return Err("unsupported HttpError alias".into());
    }
    let mut transport = read("transport.rs")?;
    transport.items.retain(|i| matches!(i, Item::Impl(_)));
    project(
        &mut out,
        transport,
        "ReqwestTransport",
        &["map_error", "map_route_aware_error"],
    );
    project(
        &mut out,
        read("route_aware_client_pool.rs")?,
        "RouteAwareRequestError",
        &["is_timeout", "is_connect", "without_url"],
    );
    emit(out, ns)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lowers_safe_formats_and_rejects_interpolation() {
        let changed = MODEL.replace("retry limit reached", "retry budget exhausted");
        let output = emit(parse(&changed).unwrap(), "demo.errors").unwrap();
        assert!(output.contains(".RetryLimit => \"retry budget exhausted\""));
        for invalid in ["$body", "{url}", "{max_bytes}", "bad\\ntext"] {
            let src = MODEL.replace("retry limit reached", invalid);
            assert!(emit(parse(&src).unwrap(), "demo.errors").is_err());
        }
    }
    #[test]
    fn validates_redaction_priority_and_deadline() {
        let out = emit(parse(MODEL).unwrap(), "demo.errors").unwrap();
        assert!(out.contains("headers: Option<demo.request_ids.CodexHeaderMap>"));
        assert!(out.contains("Connection(RouteAwareRequestError)"));
        for (before, after) in [
            ("err.without_url()", "err"),
            ("err.is_connect()", "err.is_timeout()"),
            ("*retry_after", "None"),
            ("status: StatusCode", "status: usize"),
            ("error.without_url()", "error"),
            ("Self::Timeout", "Self::RetryLimit"),
        ] {
            assert!(MODEL.contains(before));
            assert!(emit(parse(&MODEL.replace(before, after)).unwrap(), "demo.errors").is_err());
        }
    }
}
