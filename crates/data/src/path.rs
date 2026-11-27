//! Refractor paths are case-insensitive and use either `\` or `/`.

/// Lower-case (ASCII only, like the C locale), convert to `/`, collapse `//`
/// and resolve `.` / `..`.
pub fn normalize(p: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for part in p.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part.to_ascii_lowercase()),
        }
    }
    parts.join("/")
}

/// Directory part of a normalized path ("" at the root).
pub fn parent(normalized: &str) -> String {
    match normalized.rfind('/') {
        Some(pos) => normalized[..pos].to_string(),
        None => String::new(),
    }
}

pub fn join(base: &str, rel: &str) -> String {
    if base.is_empty() {
        normalize(rel)
    } else {
        normalize(&format!("{base}/{rel}"))
    }
}

pub fn iequals(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

pub fn to_lower(s: &str) -> String {
    s.to_ascii_lowercase()
}
