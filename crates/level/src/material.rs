//! `.rs` shader files: one `subshader` per mesh material.
//!
//! ```text
//! subshader "hangar1_m1_Material14" "StandardMesh/Default"
//! {
//!     lighting true;
//!     materialDiffuse 1 1 1;
//!     transparent true;
//!     twosided true;
//!     alphaTestRef 0.7;
//!     texture "texture/HANSA3";
//! }
//! ```

use std::collections::BTreeMap;

use respawn::Vfs;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Subshader {
    /// Original spelling; matches a `.sm` material name case-insensitively.
    pub name: String,
    /// Shader family, e.g. "StandardMesh/Default".
    pub shader: String,
    /// Statements in order, keys lower-cased, e.g. ("texture", ["texture/HANSA3"]).
    pub props: Vec<(String, Vec<String>)>,
}

impl Subshader {
    pub fn get(&self, key: &str) -> Option<&[String]> {
        self.props.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_slice())
    }
    fn flag(&self, key: &str) -> bool {
        self.get(key).and_then(|v| v.first()).is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1")
    }
    fn floats(&self, key: &str) -> Vec<f32> {
        self.get(key).unwrap_or_default().iter().filter_map(|v| v.parse().ok()).collect()
    }

    /// The texture path as written, without extension (e.g. "texture/HANSA3").
    pub fn texture(&self) -> Option<&str> {
        self.get("texture").and_then(|v| v.first()).map(String::as_str)
    }
    pub fn transparent(&self) -> bool {
        self.flag("transparent")
    }
    /// `textureFade true`: fades out near the camera (doorway/window stand-ins).
    pub fn texture_fade(&self) -> bool {
        self.flag("texturefade")
    }
    pub fn two_sided(&self) -> bool {
        self.flag("twosided")
    }
    pub fn lighting(&self) -> bool {
        self.get("lighting").is_none() || self.flag("lighting")
    }
    pub fn depth_write(&self) -> bool {
        self.get("depthwrite").is_none() || self.flag("depthwrite")
    }
    pub fn alpha_test_ref(&self) -> Option<f32> {
        self.floats("alphatestref").first().copied()
    }
    pub fn diffuse(&self) -> [f32; 3] {
        match self.floats("materialdiffuse")[..] {
            [r, g, b, ..] => [r, g, b],
            _ => [1.0; 3],
        }
    }
    pub fn specular(&self) -> Option<([f32; 3], f32)> {
        if !self.flag("lightingspecular") {
            return None;
        }
        let c = match self.floats("materialspecular")[..] {
            [r, g, b, ..] => [r, g, b],
            _ => [0.0; 3],
        };
        Some((c, self.floats("materialspecularpower").first().copied().unwrap_or(1.0)))
    }
    /// Additive or other blending (`blendSrc` / `blendDest`), lower-cased.
    pub fn blend(&self) -> Option<(String, String)> {
        let s = self.get("blendsrc")?.first()?.to_ascii_lowercase();
        let d = self.get("blenddest")?.first()?.to_ascii_lowercase();
        Some((s, d))
    }
}

/// A parsed `.rs` file, keyed by lower-cased subshader name.
#[derive(Clone, Debug, Default)]
pub struct RsFile {
    pub subshaders: BTreeMap<String, Subshader>,
}

impl RsFile {
    pub fn parse(text: &str) -> RsFile {
        let toks = tokens(text);
        let mut out = RsFile::default();
        let mut i = 0;
        while i < toks.len() {
            if !toks[i].0.eq_ignore_ascii_case("subshader") || toks[i].1 {
                i += 1;
                continue;
            }
            let name = toks.get(i + 1).map(|t| t.0.clone()).unwrap_or_default();
            let shader = toks.get(i + 2).filter(|t| t.0 != "{").map(|t| t.0.clone()).unwrap_or_default();
            // Find the body.
            while i < toks.len() && toks[i].0 != "{" {
                i += 1;
            }
            i += 1;
            let mut sub = Subshader { name: name.clone(), shader, props: Vec::new() };
            let mut stmt: Vec<String> = Vec::new();
            while i < toks.len() && !(toks[i].0 == "}" && !toks[i].1) {
                let (t, quoted) = &toks[i];
                if t == ";" && !quoted {
                    if let Some((k, rest)) = stmt.split_first() {
                        sub.props.push((k.to_ascii_lowercase(), rest.to_vec()));
                    }
                    stmt.clear();
                } else {
                    stmt.push(t.clone());
                }
                i += 1;
            }
            if let Some((k, rest)) = stmt.split_first() {
                sub.props.push((k.to_ascii_lowercase(), rest.to_vec()));
            }
            out.subshaders.insert(name.to_ascii_lowercase(), sub);
            i += 1;
        }
        out
    }

    pub fn get(&self, material: &str) -> Option<&Subshader> {
        self.subshaders.get(&material.to_ascii_lowercase())
    }
}

/// Tokens with a flag for "was quoted". `{`, `}` and `;` are separate tokens.
fn tokens(text: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '"' {
            chars.next();
            let mut s = String::new();
            for c in chars.by_ref() {
                if c == '"' {
                    break;
                }
                s.push(c);
            }
            out.push((s, true));
        } else if c == '/' && chars.clone().nth(1) == Some('/') {
            // `//` line comment
            for c in chars.by_ref() {
                if c == '\n' {
                    break;
                }
            }
        } else if matches!(c, '{' | '}' | ';') {
            chars.next();
            out.push((c.to_string(), false));
        } else {
            let mut s = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() || matches!(c, '{' | '}' | ';' | '"') {
                    break;
                }
                s.push(c);
                chars.next();
            }
            out.push((s, false));
        }
    }
    out
}

/// Resolve a texture reference (e.g. "texture/HANSA2_S") to a VFS path.
///
/// Search order: the level's own `texture/` folder (`level_dir`, e.g.
/// "bf1942/levels/berlin"), then the `textureManager.alternativePath`
/// (e.g. `Texture/Pacific`, theatre-specific variants), then the shared path.
/// `.dds` is preferred over `.tga`.
pub fn resolve_texture(vfs: &Vfs, name: &str, alternative: Option<&str>, level_dir: Option<&str>) -> Option<String> {
    let name = respawn::path::normalize(name);
    let stem = name.strip_suffix(".dds").or_else(|| name.strip_suffix(".tga")).unwrap_or(&name).to_string();
    let mut stems = Vec::new();
    if let (Some(level), Some(rest)) = (level_dir, stem.strip_prefix("texture/")) {
        stems.push(format!("{level}/texture/{rest}"));
    }
    if let Some(alt) = alternative {
        let alt = respawn::path::normalize(alt);
        if let Some(rest) = stem.strip_prefix("texture/") {
            stems.push(format!("{alt}/{rest}"));
        }
    }
    stems.push(stem);
    for s in &stems {
        for ext in ["dds", "tga"] {
            let p = format!("{s}.{ext}");
            if vfs.exists(&p) {
                return Some(p);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_subshaders() {
        let rs = RsFile::parse(
            "subshader \"hangar1_m1_Material14\" \"StandardMesh/Default\"\n{\n\tlighting true;\n\tmaterialDiffuse 0.8 0.8 0.8;\n\
             \ttransparent true;\n\ttwosided true;\n\tdepthWrite false;\n\talphaTestRef 0.7;\n\ttexture \"texture/HANSA3\";\n}\n\n\
             subshader \"Other\" \"StandardMesh/Default\" { texture \"texture/x\"; lightingSpecular true; materialSpecular 0.1 0.2 0.3; materialSpecularPower 12.5 }",
        );
        assert_eq!(rs.subshaders.len(), 2);
        let s = rs.get("HANGAR1_M1_MATERIAL14").unwrap();
        assert_eq!(s.shader, "StandardMesh/Default");
        assert_eq!(s.texture(), Some("texture/HANSA3"));
        assert!(s.transparent() && s.two_sided() && !s.depth_write() && s.lighting());
        assert_eq!(s.alpha_test_ref(), Some(0.7));
        assert_eq!(s.diffuse(), [0.8, 0.8, 0.8]);
        assert_eq!(s.specular(), None);
        let o = rs.get("other").unwrap();
        assert_eq!(o.specular(), Some(([0.1, 0.2, 0.3], 12.5)));
        assert!(!o.transparent() && o.depth_write());
    }

    #[test]
    fn parse_survives_garbage() {
        for s in ["", "subshader", "subshader \"a\"", "subshader \"a\" \"b\" { x", "}}}{{;;\"", "subshader \"a\" { ; ; }"] {
            let _ = RsFile::parse(s);
        }
    }
}
