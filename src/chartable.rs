//! Use a caller-supplied sparse Unicode oracle for a pure scalar expansion.
//! Unlisted scalars map to themselves. The compiler never runs external code.
use std::fmt::Write;
pub struct Binding<'a> {
    pub package: &'a str,
    pub dependency: &'a str,
    pub function: &'a str,
    pub table: &'a str,
}

pub fn emit(name: &str, source: &str) -> Result<String, String> {
    if !super::ident(name) {
        return Err("invalid binding name".into());
    }
    let mut rows = Vec::<(u32, u32, Option<u32>)>::new();
    for line in source.lines() {
        let nums = line
            .split_ascii_whitespace()
            .map(|field| {
                field
                    .parse::<u32>()
                    .ok()
                    .filter(|n| char::from_u32(*n).is_some())
                    .ok_or("invalid scalar")
            })
            .collect::<Result<Vec<_>, _>>()?;
        let (key, first, extra) = match nums.as_slice() {
            [a, b] if a != b => (*a, *b, None),
            [a, b, c] => (*a, *b, Some(*c)),
            _ => return Err("expected a nonidentity mapping of one or two scalars".into()),
        };
        if rows.last().is_some_and(|r| r.0 >= key) {
            return Err("unordered or duplicate scalar".into());
        }
        rows.push((key, first, extra));
    }
    if rows.is_empty() {
        return Err("missing scalar mappings".into());
    }
    let mut out = String::from("\npriv fn fold_scalar(c: u32) -> u32 {\n");
    let mut singles = String::new();
    let mut extra = String::new();
    let mut i = 0;
    while i < rows.len() {
        let (start, first, second) = rows[i];
        if let Some(c) = second {
            writeln!(extra, "    if c == {start} {{ return .Some({c}) }}").unwrap()
        }
        let mut best = 1;
        let mut stride = 1;
        for step in [1u32, 2] {
            let mut count = 1;
            while i + count < rows.len() {
                let offset = step * count as u32;
                if rows[i + count] != (start + offset, first + offset, None) {
                    break;
                }
                count += 1;
            }
            if count > best {
                best = count;
                stride = step;
            }
        }
        if best >= 3 {
            let last = rows[i + best - 1].0;
            let parity = if stride == 2 {
                format!(" && c % 2 == {}", start % 2)
            } else {
                String::new()
            };
            writeln!(
                out,
                "    if c >= {start} && c <= {last}{parity} {{ return c - {start} + {first} }}"
            )
            .unwrap();
            i += best;
        } else {
            writeln!(singles, "        {start} => {first},").unwrap();
            i += 1;
        }
    }
    write!(out,"    match c {{\n{singles}        _ => c,\n    }}\n}}\n\npriv fn second_scalar(c: u32) -> Option<u32> {{\n{extra}    .None\n}}\n\npriv fn {name}(c: u32) -> Vec<u32> {{\n    let first = fold_scalar(c)\n    if second_scalar(c) is .Some(next) {{ return [first, next] }}\n    [first]\n}}\n").unwrap();
    Ok(out)
}

#[test]
fn validated_scalar_ranges() {
    let code = emit("lower", "65 97\n67 99\n69 101\n304 105 775").unwrap();
    assert!(code.contains("c % 2 == 1"));
    assert!(code.contains(".Some(775)"));
    for invalid in [
        "",
        "65 65",
        "65 97\n65 97",
        "55296 1",
        "1 1114112",
        "1 2 3 4",
        "1; 2",
    ] {
        assert!(emit("lower", invalid).is_err())
    }
}
