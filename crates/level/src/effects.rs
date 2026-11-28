//! Effect templates (docs/spec/effects.md): `EffectBundle`s, `Emitter`s, `SpriteParticle`s
//! and mesh `Particle`s from the object registry, as typed data a renderer can run.
//!
//! Nothing here draws or samples a clock; [`Crd::sample`] takes a caller's [`Rng`].

use std::collections::HashMap;

use glam::{Affine3A, Vec3};
use respawn::script::{parse_f32_prefix, ObjectTemplate, TemplateRegistry};

use crate::level::children;

/// Small xorshift generator for effect randomness (visual only; not the sim's generator).
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.max(1))
    }

    /// Uniform in [0, 1).
    pub fn next_f32(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CrdKind {
    None,
    Uniform,
    Exponential,
    Normal,
}

/// A `CRD_<TYPE>/a/b/mirror` script value (spec 2.1). A plain number is `CRD_NONE`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crd {
    pub kind: CrdKind,
    pub a: f32,
    pub b: f32,
    pub mirror: bool,
}

impl Crd {
    pub const fn constant(v: f32) -> Crd {
        Crd { kind: CrdKind::None, a: v, b: 0.0, mirror: false }
    }

    pub fn parse(s: &str) -> Option<Crd> {
        let parts: Vec<&str> = s.split('/').collect();
        let head = parts[0].to_ascii_uppercase();
        let kind = match head.as_str() {
            "CRD_NONE" => CrdKind::None,
            "CRD_UNIFORM" => CrdKind::Uniform,
            "CRD_EXPONENTIAL" => CrdKind::Exponential,
            "CRD_NORMAL" => CrdKind::Normal,
            _ => return parse_f32_prefix(s).map(Crd::constant),
        };
        let num = |i: usize| parts.get(i).and_then(|v| parse_f32_prefix(v)).unwrap_or(0.0);
        Some(Crd { kind, a: num(1), b: num(2), mirror: num(3) != 0.0 })
    }

    pub fn sample(&self, rng: &mut Rng) -> f32 {
        let v = match self.kind {
            CrdKind::None => self.a,
            CrdKind::Uniform => self.a + (self.b - self.a) * rng.next_f32(),
            CrdKind::Exponential => -(1.0 - rng.next_f32()).ln() * self.a,
            CrdKind::Normal => {
                // Polar Box-Muller.
                loop {
                    let x = rng.next_f32() * 2.0 - 1.0;
                    let y = rng.next_f32() * 2.0 - 1.0;
                    let r = x * x + y * y;
                    if r > 0.0 && r < 1.0 {
                        break self.a + self.b * x * (-2.0 * r.ln() / r).sqrt();
                    }
                }
            }
        };
        if self.mirror && rng.next_f32() < 0.5 {
            -v
        } else {
            v
        }
    }

    /// Largest value a draw can take (ignoring the sign flip), for bounds.
    pub fn max(&self) -> f32 {
        match self.kind {
            CrdKind::None => self.a,
            CrdKind::Uniform => self.a.max(self.b),
            CrdKind::Exponential => self.a * 3.0,
            CrdKind::Normal => self.a + 2.0 * self.b.abs(),
        }
    }
}

/// A `pct/v1/v2/...|pct/...` curve (spec 2.2), resampled into 101 entries like the game.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve<const N: usize> {
    pub table: Vec<[f32; N]>,
}

impl<const N: usize> Curve<N> {
    pub fn flat(v: [f32; N]) -> Curve<N> {
        Curve { table: vec![v; 101] }
    }

    /// Keys in order; an empty or unreadable list gives `default` everywhere.
    pub fn parse(s: &str, default: [f32; N]) -> Curve<N> {
        let mut keys: Vec<(f32, [f32; N])> = Vec::new();
        for k in s.split('|') {
            let nums: Vec<f32> = k.split('/').filter_map(|v| parse_f32_prefix(v.trim())).collect();
            if nums.len() < N + 1 {
                continue;
            }
            let mut v = [0.0; N];
            v.copy_from_slice(&nums[1..=N]);
            keys.push((nums[0].clamp(0.0, 100.0), v));
        }
        if keys.is_empty() {
            return Curve::flat(default);
        }
        keys.sort_by(|a, b| a.0.total_cmp(&b.0));
        let table = (0..=100)
            .map(|i| {
                let t = i as f32;
                let next = keys.iter().position(|k| k.0 >= t);
                match next {
                    None => keys[keys.len() - 1].1,
                    Some(0) => keys[0].1,
                    Some(j) => {
                        let (t0, a) = keys[j - 1];
                        let (t1, b) = keys[j];
                        let f = if t1 > t0 { (t - t0) / (t1 - t0) } else { 1.0 };
                        std::array::from_fn(|c| a[c] + (b[c] - a[c]) * f)
                    }
                }
            })
            .collect();
        Curve { table }
    }

    /// Value at `t` in 0..1 of the lifetime, linear between table entries.
    pub fn at(&self, t: f32) -> [f32; N] {
        let x = (t.clamp(0.0, 1.0) * 100.0).min(100.0);
        let i = (x as usize).min(99);
        let f = x - i as f32;
        let (a, b) = (self.table[i], self.table[i + 1]);
        std::array::from_fn(|c| a[c] + (b[c] - a[c]) * f)
    }
}

/// One child of a bundle: an emitter or another bundle, in the bundle's frame (right-handed).
#[derive(Clone, Debug)]
pub struct BundleChild {
    pub template: String,
    pub transform: Affine3A,
}

#[derive(Clone, Debug)]
pub struct EffectBundle {
    pub name: String,
    pub children: Vec<BundleChild>,
    /// Negative: lives until its children are done.
    pub time_to_live: Crd,
}

/// Which view an emitter shows in (spec 4.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Both,
    FirstPerson,
    ThirdPerson,
}

#[derive(Clone, Debug)]
pub struct Emitter {
    pub name: String,
    /// Particle template (lower-cased).
    pub template: String,
    pub time_to_live: Crd,
    pub delay: Crd,
    pub intensity: Crd,
    pub intensity_over_time: Curve<1>,
    /// Right, up, dof (Refractor +z; right-handed -z).
    pub relative_position: [Crd; 3],
    pub positional_speed: [Crd; 3],
    pub rotational_speed: [Crd; 3],
    pub start_rotation: Crd,
    pub add_emitter_speed: bool,
    pub emitter_speed_scale: f32,
    pub looping: bool,
    pub start_probability: f32,
    pub lod_distance: f32,
    pub view: View,
}

/// How a particle is blended over the scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Blend {
    /// `src * srcAlpha + dst` (destBlendMode BMOne).
    Additive,
    /// `src * srcAlpha + dst * (1 - srcAlpha)`.
    Alpha,
}

#[derive(Clone, Debug)]
pub struct Sprite {
    /// Texture name as written (e.g. "e_fire4"); resolve under `texture/`.
    pub texture: String,
    pub blend: Blend,
    pub colour_over_time: Curve<4>,
    pub init_rotation: Crd,
    pub rotation_speed: Crd,
    pub rotation_speed_over_time: Curve<1>,
    pub xy_ratio: Crd,
    pub xy_ratio_over_time: Curve<1>,
    pub frames: u32,
    pub init_frame: Crd,
    pub animation_speed: Crd,
}

#[derive(Clone, Debug)]
pub struct MeshParticle {
    /// The `GeometryTemplate` name or `StandardMesh:` file, lower-cased, prefix removed.
    pub geometry: String,
    pub size_modifier: Vec3,
    pub alpha_over_time: Curve<1>,
}

#[derive(Clone, Debug)]
pub enum ParticleLook {
    Sprite(Sprite),
    Mesh(MeshParticle),
}

#[derive(Clone, Debug)]
pub struct ParticleTemplate {
    pub name: String,
    pub time_to_live: Crd,
    pub size: Crd,
    pub size_over_time: Curve<1>,
    pub gravity: Crd,
    pub gravity_over_time: Curve<1>,
    pub drag: Crd,
    pub drag_over_time: Curve<1>,
    pub look: ParticleLook,
}

/// An effect a weapon starts when it fires (spec 6.1), in the weapon's frame.
#[derive(Clone, Debug)]
pub struct WeaponEffect {
    pub bundle: String,
    pub transform: Affine3A,
    pub start_on_effects: bool,
}

/// `addArmorEffect <hp> <effect> <x/y/z>` (spec 6.3).
#[derive(Clone, Debug)]
pub struct ArmorEffect {
    pub hit_points: f32,
    pub bundle: String,
    pub offset: Vec3,
}

/// Every effect template in an object registry. Keys are lower-cased.
#[derive(Clone, Debug, Default)]
pub struct EffectLibrary {
    pub bundles: HashMap<String, EffectBundle>,
    pub emitters: HashMap<String, Emitter>,
    pub particles: HashMap<String, ParticleTemplate>,
    pub weapons: HashMap<String, Vec<WeaponEffect>>,
    pub armor: HashMap<String, Vec<ArmorEffect>>,
}

fn first<'a>(t: &'a ObjectTemplate, prop: &str) -> Option<&'a str> {
    t.find(prop).and_then(|p| p.args.first()).map(String::as_str)
}

fn crd(t: &ObjectTemplate, prop: &str, default: Crd) -> Crd {
    first(t, prop).and_then(Crd::parse).unwrap_or(default)
}

fn num(t: &ObjectTemplate, prop: &str, default: f32) -> f32 {
    first(t, prop).and_then(parse_f32_prefix).unwrap_or(default)
}

fn flag(t: &ObjectTemplate, prop: &str) -> bool {
    num(t, prop, 0.0) != 0.0
}

fn curve<const N: usize>(t: &ObjectTemplate, prop: &str, default: [f32; N]) -> Curve<N> {
    first(t, prop).map_or_else(|| Curve::flat(default), |s| Curve::parse(s, default))
}

fn vec3(s: &str) -> Option<Vec3> {
    let v: Vec<f32> = s.split('/').filter_map(parse_f32_prefix).collect();
    (v.len() == 3).then(|| Vec3::new(v[0], v[1], v[2]))
}

impl EffectBundle {
    pub fn from_template(t: &ObjectTemplate) -> EffectBundle {
        EffectBundle {
            name: t.name.clone(),
            children: children(t).into_iter().map(|(template, transform)| BundleChild { template, transform }).collect(),
            time_to_live: crd(t, "timetolive", Crd::constant(-1.0)),
        }
    }
}

impl Emitter {
    pub fn from_template(t: &ObjectTemplate) -> Emitter {
        let zero = Crd::constant(0.0);
        let axes = |what: &str| ["right", "up", "dof"].map(|a| crd(t, &format!("{what}in{a}"), zero));
        let view = if flag(t, "showinfirstperson") && !flag(t, "showinthirdperson") {
            View::FirstPerson
        } else if flag(t, "showinthirdperson") && !flag(t, "showinfirstperson") {
            View::ThirdPerson
        } else {
            View::Both
        };
        Emitter {
            name: t.name.clone(),
            template: first(t, "template").unwrap_or_default().to_ascii_lowercase(),
            // Executable defaults (spec 7).
            time_to_live: crd(t, "timetolive", Crd::constant(10.0)),
            delay: crd(t, "delay", zero),
            intensity: crd(t, "intensity", Crd { kind: CrdKind::Uniform, a: 0.0, b: 1.0, mirror: false }),
            intensity_over_time: curve(t, "intensityovertime", [1.0]),
            relative_position: axes("relativeposition"),
            positional_speed: axes("positionalspeed"),
            rotational_speed: axes("rotationalspeed"),
            start_rotation: crd(t, "startrotation", zero),
            add_emitter_speed: flag(t, "addemitterspeed"),
            emitter_speed_scale: num(t, "emitterspeedscale", 1.0),
            looping: flag(t, "looping"),
            start_probability: num(t, "startprobability", 1.0),
            lod_distance: num(t, "loddistance", 300.0),
            view,
        }
    }
}

impl ParticleTemplate {
    /// A `SpriteParticle` or `Particle` template; `None` for other kinds.
    pub fn from_template(t: &ObjectTemplate) -> Option<ParticleTemplate> {
        let one = Crd::constant(1.0);
        let look = if t.kind.eq_ignore_ascii_case("spriteparticle") {
            let dest = first(t, "destblendmode").unwrap_or("BMInvSourceAlpha").to_ascii_lowercase();
            ParticleLook::Sprite(Sprite {
                texture: first(t, "texture").unwrap_or_default().to_string(),
                blend: if dest == "bmone" { Blend::Additive } else { Blend::Alpha },
                colour_over_time: curve(t, "colorrgbaovertime", [255.0; 4]),
                init_rotation: crd(t, "initrotation", Crd::constant(0.0)),
                rotation_speed: crd(t, "rotationspeed", Crd::constant(0.0)),
                rotation_speed_over_time: curve(t, "rotationspeedovertime", [1.0]),
                xy_ratio: crd(t, "xysizeratio", one),
                xy_ratio_over_time: curve(t, "xysizeratioovertime", [1.0]),
                frames: num(t, "numanimationframes", 1.0).max(1.0) as u32,
                init_frame: crd(t, "initanimationframe", Crd::constant(0.0)),
                animation_speed: crd(t, "animationspeed", Crd::constant(0.0)),
            })
        } else if t.kind.eq_ignore_ascii_case("particle") {
            let g = first(t, "geometry").unwrap_or_default().to_ascii_lowercase();
            let g = g.strip_prefix("standardmesh:").unwrap_or(&g).to_string();
            ParticleLook::Mesh(MeshParticle {
                geometry: g,
                size_modifier: first(t, "sizemodifier").and_then(vec3).unwrap_or(Vec3::ONE),
                alpha_over_time: curve(t, "alphaovertime", [1.0]),
            })
        } else {
            return None;
        };
        Some(ParticleTemplate {
            name: t.name.clone(),
            time_to_live: crd(t, "timetolive", one),
            size: crd(t, "size", one),
            size_over_time: curve(t, "sizeovertime", [1.0]),
            gravity: crd(t, "gravitymodifier", one),
            gravity_over_time: curve(t, "gravitymodifierovertime", [1.0]),
            drag: crd(t, "drag", Crd::constant(0.0)),
            drag_over_time: curve(t, "dragovertime", [1.0]),
            look,
        })
    }
}

impl EffectLibrary {
    /// Collect every effect template from the `ObjectTemplate` registry, plus the effects
    /// weapons start when firing and vehicles' armour effects.
    pub fn from_registry(objects: &TemplateRegistry) -> EffectLibrary {
        let mut lib = EffectLibrary::default();
        for (key, t) in objects.all() {
            match t.kind.to_ascii_lowercase().as_str() {
                "effectbundle" => {
                    lib.bundles.insert(key.clone(), EffectBundle::from_template(t));
                }
                "emitter" => {
                    lib.emitters.insert(key.clone(), Emitter::from_template(t));
                }
                "spriteparticle" | "particle" => {
                    if let Some(p) = ParticleTemplate::from_template(t) {
                        lib.particles.insert(key.clone(), p);
                    }
                }
                _ => {}
            }
        }
        for (key, t) in objects.all() {
            let kind = t.kind.to_ascii_lowercase();
            if kind.contains("firearm") {
                let mut start = Vec::new();
                let mut current: Option<String> = None;
                for p in &t.properties {
                    match p.name.as_str() {
                        "addtemplate" => current = p.args.first().map(|a| a.to_ascii_lowercase()),
                        "startoneffects" => {
                            if let Some(c) = &current {
                                start.push((c.clone(), p.args.first().is_some_and(|a| a.trim() != "0")));
                            }
                        }
                        _ => {}
                    }
                }
                let fx: Vec<WeaponEffect> = children(t)
                    .into_iter()
                    .filter(|(n, _)| lib.bundles.contains_key(n))
                    .map(|(bundle, transform)| {
                        let start_on_effects = start.iter().rev().find(|(n, _)| *n == bundle).is_some_and(|s| s.1);
                        WeaponEffect { bundle, transform, start_on_effects }
                    })
                    .collect();
                if !fx.is_empty() {
                    lib.weapons.insert(key.clone(), fx);
                }
            }
            let armor: Vec<ArmorEffect> = t
                .properties
                .iter()
                .filter(|p| p.name == "addarmoreffect" && p.args.len() >= 2)
                .map(|p| ArmorEffect {
                    hit_points: parse_f32_prefix(&p.args[0]).unwrap_or(0.0),
                    bundle: p.args[1].to_ascii_lowercase(),
                    offset: p.args.get(2).and_then(|s| vec3(s)).map_or(Vec3::ZERO, |v| Vec3::new(v.x, v.y, -v.z)),
                })
                .collect();
            if !armor.is_empty() {
                lib.armor.insert(key.clone(), armor);
            }
        }
        lib
    }

    /// Every particle template a bundle can spawn (through nested bundles and emitters).
    pub fn particles_of(&self, bundle: &str) -> Vec<&ParticleTemplate> {
        let mut out = Vec::new();
        self.collect(&bundle.to_ascii_lowercase(), &mut out, 0);
        out
    }

    fn collect<'a>(&'a self, name: &str, out: &mut Vec<&'a ParticleTemplate>, depth: usize) {
        if depth > 8 {
            return;
        }
        if let Some(b) = self.bundles.get(name) {
            for c in &b.children {
                self.collect(&c.template, out, depth + 1);
            }
        } else if let Some(e) = self.emitters.get(name) {
            if let Some(p) = self.particles.get(&e.template) {
                if !out.iter().any(|q| std::ptr::eq(*q, p)) {
                    out.push(p);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crd_values() {
        assert_eq!(Crd::parse("CRD_NONE/0.07/0/0"), Some(Crd::constant(0.07)));
        let u = Crd::parse("CRD_UNIFORM/0/0.5/1").unwrap();
        assert_eq!((u.kind, u.a, u.b, u.mirror), (CrdKind::Uniform, 0.0, 0.5, true));
        assert_eq!(Crd::parse("2.5"), Some(Crd::constant(2.5)));
        let mut rng = Rng::new(7);
        let r = Crd::parse("CRD_UNIFORM/10/30/0").unwrap();
        for _ in 0..200 {
            let v = r.sample(&mut rng);
            assert!((10.0..=30.0).contains(&v), "{v}");
        }
        // Reversed bounds still draw between them.
        let r = Crd::parse("CRD_UNIFORM/2/0/0").unwrap();
        assert!((0.0..=2.0).contains(&r.sample(&mut rng)));
        let mut neg = false;
        for _ in 0..100 {
            neg |= u.sample(&mut rng) < 0.0;
        }
        assert!(neg, "mirror never flipped");
    }

    #[test]
    fn curves_resample_linearly() {
        let c: Curve<1> = Curve::parse("0/0.310007|100/1", [1.0]);
        assert!((c.at(0.0)[0] - 0.31).abs() < 1e-3);
        assert!((c.at(0.5)[0] - 0.655).abs() < 1e-3);
        assert!((c.at(1.0)[0] - 1.0).abs() < 1e-6);
        let rgba: Curve<4> = Curve::parse("0/255/255/128/255|77/255/157/29/172|100/255/128/0/65", [255.0; 4]);
        assert_eq!(rgba.at(0.0), [255.0, 255.0, 128.0, 255.0]);
        assert!((rgba.at(0.77)[1] - 157.0).abs() < 1e-3);
        // Keys that start late hold the first value before them.
        let late: Curve<1> = Curve::parse("50/2|100/4", [1.0]);
        assert_eq!(late.at(0.1), [2.0]);
        // No keys: the default.
        assert_eq!(Curve::<1>::parse("", [1.0]).at(0.3), [1.0]);
    }
}
