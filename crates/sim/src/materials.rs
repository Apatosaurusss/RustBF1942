//! The MaterialManager table (docs/spec/hit-detection.md section 2).
//!
//! Materials carry an attack group, a defence group, a base damage and contact
//! physics values. A sparse table of cells `[attackGroup][defenceGroup]` holds the
//! damage multiplier and the impact effect. A pair with no cell does no damage; a
//! cell starts at 1.0 when first created.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use respawn::script::ConInterpreter;
use respawn::Vfs;

/// The script the game runs to build the table (it `run`s the defines and every weapon file).
pub const SETTINGS_SCRIPT: &str = "bf1942/game/materialmanagersettings.con";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    pub att_group: i32,
    pub def_group: i32,
    /// Base damage when this material is the attacker.
    pub damage: f32,
    pub friction: f32,
    pub elasticity: f32,
    pub resistance: f32,
}

impl Default for Material {
    fn default() -> Self {
        Material { att_group: -1, def_group: -1, damage: 0.0, friction: 1.0, elasticity: 0.0, resistance: 0.01 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub damage_mod: f32,
    pub effect: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct MaterialTable {
    pub materials: HashMap<u32, Material>,
    pub cells: HashMap<(i32, i32), Cell>,
    current_material: Option<u32>,
    current_att: Option<i32>,
    current_def: Option<i32>,
}

impl MaterialTable {
    /// Run the game's material scripts from the VFS and return the table.
    pub fn load(vfs: Rc<RefCell<Vfs>>) -> MaterialTable {
        let mut con = ConInterpreter::new(vfs);
        let table = MaterialTable::bound(&mut con);
        con.run_file(SETTINGS_SCRIPT, &[]);
        let t = table.borrow().clone();
        t
    }

    /// A table bound to `con` as the `MaterialManager.*` handler.
    pub fn bound(con: &mut ConInterpreter) -> Rc<RefCell<MaterialTable>> {
        let t = Rc::new(RefCell::new(MaterialTable::default()));
        let h = t.clone();
        con.register_command("materialmanager.*", move |a, _| h.borrow_mut().handle(a));
        t
    }

    fn handle(&mut self, a: &[String]) {
        let num = |i: usize| a.get(i).and_then(|v| v.parse::<f32>().ok());
        let int = |i: usize| a.get(i).and_then(|v| v.parse::<i32>().ok());
        match a[0].as_str() {
            "material" => {
                if let Some(id) = int(1).filter(|v| *v >= 0) {
                    self.materials.entry(id as u32).or_default();
                    self.current_material = Some(id as u32);
                }
            }
            "materialattgroup" | "materialdefgroup" | "materialdamage" | "materialfriction" | "materialelasticity"
            | "materialresistance" => {
                let (Some(id), Some(v)) = (self.current_material, num(1)) else { return };
                let m = self.materials.entry(id).or_default();
                match a[0].as_str() {
                    "materialattgroup" => m.att_group = v as i32,
                    "materialdefgroup" => m.def_group = v as i32,
                    "materialdamage" => m.damage = v,
                    "materialfriction" => m.friction = v,
                    "materialelasticity" => m.elasticity = v,
                    _ => m.resistance = v,
                }
            }
            "attgroup" => {
                self.current_att = int(1);
                self.touch_cell();
            }
            "defgroup" => {
                self.current_def = int(1);
                self.touch_cell();
            }
            "damagemod" => {
                if let (Some(cell), Some(v)) = (self.cell_mut(), num(1)) {
                    cell.damage_mod = v;
                }
            }
            "seteffecttemplate" => {
                let name = a.get(1).cloned();
                if let Some(cell) = self.cell_mut() {
                    cell.effect = name;
                }
            }
            _ => {}
        }
    }

    /// Selecting a cell creates it (damageMod 1.0).
    fn touch_cell(&mut self) {
        let _ = self.cell_mut();
    }

    fn cell_mut(&mut self) -> Option<&mut Cell> {
        let key = (self.current_att?, self.current_def?);
        Some(self.cells.entry(key).or_insert(Cell { damage_mod: 1.0, effect: None }))
    }

    /// A material, falling back to material 0 for unknown ids.
    pub fn material(&self, id: u32) -> Material {
        self.materials.get(&id).or_else(|| self.materials.get(&0)).copied().unwrap_or_default()
    }

    /// Damage multiplier for an attacker material hitting a defender material (0 with no cell).
    pub fn damage_mod(&self, att_mat: u32, def_mat: u32) -> f32 {
        let (a, d) = (self.material(att_mat).att_group, self.material(def_mat).def_group);
        self.cells.get(&(a, d)).map_or(0.0, |c| c.damage_mod)
    }

    pub fn effect(&self, att_mat: u32, def_mat: u32) -> Option<&str> {
        let (a, d) = (self.material(att_mat).att_group, self.material(def_mat).def_group);
        self.cells.get(&(a, d)).and_then(|c| c.effect.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_from_script() {
        let mut con = ConInterpreter::new(Rc::new(RefCell::new(Vfs::new())));
        let t = MaterialTable::bound(&mut con);
        con.run_string(
            "MaterialManager.material 219\nMaterialManager.materialAttGroup 219\nMaterialManager.materialDefGroup 219\n\
             MaterialManager.materialDamage 5\n\
             MaterialManager.material 40\nMaterialManager.materialAttGroup 40\nMaterialManager.materialDefGroup 40\n\
             MaterialManager.attGroup 219\nMaterialManager.defGroup 40\nMaterialManager.damageMod 10\n\
             MaterialManager.setEffectTemplate e_blood01\n\
             MaterialManager.attGroup 219\nMaterialManager.defGroup 219\nMaterialManager.setEffectTemplate e_spark\n",
            "<t>",
            &[],
        );
        let t = t.borrow();
        assert_eq!(t.material(219).damage, 5.0);
        assert_eq!(t.damage_mod(219, 40), 10.0);
        assert_eq!(t.effect(219, 40), Some("e_blood01"));
        // A cell created only for an effect deals full damage (spec 2.2).
        assert_eq!(t.damage_mod(219, 219), 1.0);
        // No cell: no damage.
        assert_eq!(t.damage_mod(40, 219), 0.0);
    }
}
