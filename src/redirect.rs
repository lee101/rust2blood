//! Lower the route-aware HTTP policy. Normalize the variable parts before
//! comparing control flow so a change to replay or redaction fails closed.
use quote::ToTokens;
use syn::{Expr, Item, Stmt};
type Result<T> = std::result::Result<T, String>;
const SHAPE: &str = include_str!("redirect.rs.in");

fn status(name: &str) -> Result<u16> {
    Ok(match name {
        "MOVED_PERMANENTLY" => 301,
        "FOUND" => 302,
        "SEE_OTHER" => 303,
        "TEMPORARY_REDIRECT" => 307,
        "PERMANENT_REDIRECT" => 308,
        "MULTIPLE_CHOICES" => 300,
        "NOT_MODIFIED" => 304,
        _ => return Err(format!("unknown redirect status {name}")),
    })
}

fn headers(expr: &mut Expr) -> Result<String> {
    let Expr::Array(array) = expr else {
        return Err("expected header list".into());
    };
    if array.elems.is_empty() || !array.attrs.is_empty() {
        return Err("invalid header list".into());
    }
    let mut names = Vec::new();
    for elem in &array.elems {
        let Expr::Path(p) = elem else {
            return Err("expected header constant".into());
        };
        let name = p.path.get_ident().ok_or("qualified header")?.to_string();
        if !p.attrs.is_empty()
            || !matches!(
                name.as_str(),
                "CONTENT_TYPE"
                    | "CONTENT_LENGTH"
                    | "CONTENT_ENCODING"
                    | "TRANSFER_ENCODING"
                    | "AUTHORIZATION"
                    | "COOKIE"
                    | "PROXY_AUTHORIZATION"
                    | "WWW_AUTHENTICATE"
                    | "REFERER"
                    | "LOCATION"
            )
        {
            return Err("unsupported redirect header".into());
        }
        names.push(format!(
            "std.text.eq_ignore_ascii_case(name, \"{}\")",
            name.to_lowercase().replace('_', "-")
        ));
    }
    *expr = syn::parse_quote!([HEADER_SET]);
    Ok(names.join(" || "))
}
struct Policy {
    shape: String,
    limit: usize,
    guard: String,
    entity: String,
    credentials: String,
}
fn extract(src: &str) -> Result<Policy> {
    let mut file = syn::parse_file(src).map_err(|e| e.to_string())?;
    file.attrs.retain(|a| !a.path().is_ident("doc"));
    let (mut limit, mut guard, mut entity, mut credentials) = (None, None, None, None);
    for item in &mut file.items {
        match item {
            Item::Const(c) if c.ident == "MAX_REDIRECTS" => {
                let Expr::Lit(v) = c.expr.as_mut() else {
                    return Err("expected hop limit".into());
                };
                let syn::Lit::Int(i) = &v.lit else {
                    return Err("noninteger hop limit".into());
                };
                limit = Some(i.base10_parse().map_err(|e: syn::Error| e.to_string())?);
                v.lit = syn::parse_quote!(0);
            }
            Item::Fn(f) if f.sig.ident == "is_redirect" => {
                let [Stmt::Expr(Expr::Macro(m), None)] = f.block.stmts.as_mut_slice() else {
                    return Err("expected redirect match".into());
                };
                let patt = m
                    .mac
                    .parse_body_with(|input: syn::parse::ParseStream| {
                        let id: syn::Ident = input.parse()?;
                        if id != "status" {
                            return Err(input.error("expected status"));
                        }
                        input.parse::<syn::Token![,]>()?;
                        syn::Pat::parse_multi(input)
                    })
                    .map_err(|e| e.to_string())?;
                let syn::Pat::Or(p) = patt else {
                    return Err("expected status alternatives".into());
                };
                let mut tests = Vec::new();
                for case in p.cases {
                    let syn::Pat::Path(p) = case else {
                        return Err("unsupported match pattern".into());
                    };
                    let path = p.to_token_stream().to_string();
                    let code = status(
                        path.strip_prefix("StatusCode :: ")
                            .ok_or("expected HTTP status")?,
                    )?;
                    tests.push(format!("status == {code}"));
                }
                guard = Some(tests.join(" || "));
                m.mac.tokens = quote::quote!(status, CODES);
            }
            Item::Fn(f)
                if f.sig.ident == "redirect_request"
                    || f.sig.ident == "remove_sensitive_headers" =>
            {
                let is_body = f.sig.ident == "redirect_request";
                let Some(Stmt::Expr(Expr::If(branch), _)) = f.block.stmts.last_mut() else {
                    return Err("expected redirect branch".into());
                };
                let Some(Stmt::Expr(Expr::ForLoop(filter), _)) =
                    branch.then_branch.stmts.first_mut()
                else {
                    return Err("expected header removal loop".into());
                };
                let predicate = headers(&mut filter.expr)?;
                if is_body {
                    entity = Some(predicate)
                } else {
                    credentials = Some(predicate)
                }
            }
            _ => (),
        }
    }
    Ok(Policy {
        shape: file.into_token_stream().to_string(),
        limit: limit.ok_or("missing hop limit")?,
        guard: guard.ok_or("missing redirect guard")?,
        entity: entity.ok_or("missing entity headers")?,
        credentials: credentials.ok_or("missing credential headers")?,
    })
}

pub fn translate(source: &str, ns: &str) -> Result<String> {
    let p = extract(source)?;
    if p.shape != extract(SHAPE)?.shape {
        return Err("unsupported redirect request, replay or origin policy".into());
    }
    Ok(format!(
        "namespace {ns}\n\n{}",
        include_str!("redirect.blood")
            .replace("@LIMIT@", &p.limit.to_string())
            .replace("@STATUS@", &p.guard)
            .replace("@ENTITY@", &p.entity)
            .replace("@CREDENTIALS@", &p.credentials)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compiled_policy_follows_rust_lists() {
        let changed = SHAPE
            .replace("usize = 10", "usize = 7")
            .replace("StatusCode::FOUND", "StatusCode::MULTIPLE_CHOICES");
        let input = SHAPE
            .replace("usize = 10", "usize = 7")
            .replacen("StatusCode::FOUND", "StatusCode::MULTIPLE_CHOICES", 1)
            .replace(
                "COOKIE, PROXY_AUTHORIZATION",
                "REFERER, PROXY_AUTHORIZATION",
            );
        let out = translate(&input, "demo").unwrap();
        assert!(
            out.contains("status == 300")
                && out.contains("{ 7 }")
                && out.contains("name, \"referer\"")
        );
        assert!(translate(&changed, "demo").is_err());
    }
    #[test]
    fn rejects_credential_and_replay_drift() {
        for (a, b) in [
            ("!same_origin", "same_origin"),
            ("Method::POST", "Method::PATCH"),
            ("set_query(None)", "set_query(Some(\"q\"))"),
            ("is_sensitive", "is_empty"),
            ("headers.remove(header)", "headers.clear()"),
        ] {
            assert!(translate(&SHAPE.replace(a, b), "demo").is_err(), "{a}");
        }
    }
}
