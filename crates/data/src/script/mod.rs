//! The Refractor `.con` script language and the template namespaces it builds.

pub mod interpreter;
pub mod template;

pub use interpreter::{tokenize, Args, CallSite, ConInterpreter};
pub use template::{ObjectTemplate, Property, TemplateRegistry};

/// Template namespaces BF1942 object and level scripts use.
pub const TEMPLATE_NAMESPACES: [&str; 7] = [
    "ObjectTemplate",
    "GeometryTemplate",
    "WeaponTemplate",
    "AiTemplate",
    "AiTemplatePlugin",
    "LodSelectorTemplate",
    "KitTemplate",
];

/// Length of the longest decimal number at the start of `s`, the way C++
/// `from_chars` reads one: `-`? digits [`.` digits] [(`e`|`E`) [`+`|`-`] digits].
fn number_prefix(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let digits = |mut i: usize| {
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        i
    };
    let start = usize::from(b.first() == Some(&b'-'));
    let mut end = digits(start);
    let mut any = end > start;
    if end < b.len() && b[end] == b'.' {
        let frac_end = digits(end + 1);
        any |= frac_end > end + 1;
        end = frac_end;
    }
    if !any {
        return None;
    }
    if end < b.len() && (b[end] == b'e' || b[end] == b'E') {
        let mut i = end + 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let exp_end = digits(i);
        if exp_end > i {
            end = exp_end;
        }
    }
    Some(end)
}

/// Float at the start of `s` (trailing text ignored), like `from_chars`.
pub fn parse_f32_prefix(s: &str) -> Option<f32> {
    s[..number_prefix(s)?].parse().ok()
}

/// The whole of `s` as a number; `None` if anything follows the number.
pub fn parse_f64_exact(s: &str) -> Option<f64> {
    if number_prefix(s)? != s.len() {
        return None;
    }
    s.parse().ok()
}

/// Integer at the start of `s` (`-`? digits), like `from_chars` for int.
pub fn parse_i32_prefix(s: &str) -> Option<i32> {
    let b = s.as_bytes();
    let start = usize::from(b.first() == Some(&b'-'));
    let mut end = start;
    while end < b.len() && b[end].is_ascii_digit() {
        end += 1;
    }
    if end == start {
        return None;
    }
    s[..end].parse().ok()
}
