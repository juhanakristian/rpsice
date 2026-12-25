//! The bundled library plus a project's own model cards.

use serde::{Deserialize, Serialize};

use super::{DeviceModel, ModelError, builtin, builtins};
use crate::schematic::ComponentKind;

/// Models available to a project. Names are unique across bundled and custom
/// models, ignoring case. Only the custom cards are saved.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<String>", into = "Vec<String>")]
pub struct ModelStore {
    custom: Vec<DeviceModel>,
}

impl ModelStore {
    /// The project's own models, in the order they were added.
    pub fn custom(&self) -> &[DeviceModel] {
        &self.custom
    }

    pub fn is_empty(&self) -> bool {
        self.custom.is_empty()
    }

    /// Find a bundled or custom model by name.
    pub fn get(&self, name: &str) -> Option<&DeviceModel> {
        builtin(name).or_else(|| self.position(name).map(|i| &self.custom[i]))
    }

    /// Models a device of `kind` can use, custom ones last.
    pub fn compatible(&self, kind: ComponentKind) -> impl Iterator<Item = &DeviceModel> {
        builtins()
            .iter()
            .chain(&self.custom)
            .filter(move |m| m.kind.accepts(kind))
    }

    /// Parse `card` and check that its name is free. `replacing` names the
    /// custom model being edited, which may keep its own name.
    pub fn check(&self, replacing: Option<&str>, card: &str) -> Result<DeviceModel, ModelError> {
        let model = DeviceModel::parse(card)?;
        if builtin(&model.name).is_some() {
            return Err(ModelError::Reserved(model.name));
        }
        let own = replacing.and_then(|name| self.position(name));
        match self.position(&model.name) {
            Some(i) if Some(i) != own => Err(ModelError::Duplicate(model.name)),
            _ => Ok(model),
        }
    }

    /// Add a custom model, or replace the one named `replacing`. Returns the
    /// saved model's name; nothing changes on error.
    pub fn save(&mut self, replacing: Option<&str>, card: &str) -> Result<String, ModelError> {
        let model = self.check(replacing, card)?;
        let name = model.name.clone();
        match replacing.and_then(|name| self.position(name)) {
            Some(i) => self.custom[i] = model,
            None => self.custom.push(model),
        }
        Ok(name)
    }

    /// Remove a custom model; bundled ones can't be removed.
    pub fn remove(&mut self, name: &str) {
        self.custom.retain(|m| !m.name.eq_ignore_ascii_case(name));
    }

    /// A free name derived from `base`, such as `2N3904_2`.
    pub fn free_name(&self, base: &str) -> String {
        (2..)
            .map(|n| format!("{base}_{n}"))
            .find(|name| self.get(name).is_none())
            .expect("an unused number exists")
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.custom
            .iter()
            .position(|m| m.name.eq_ignore_ascii_case(name))
    }
}

impl TryFrom<Vec<String>> for ModelStore {
    type Error = ModelError;

    fn try_from(cards: Vec<String>) -> Result<Self, ModelError> {
        let mut store = Self::default();
        for card in cards {
            store.save(None, &card)?;
        }
        Ok(store)
    }
}

impl From<ModelStore> for Vec<String> {
    fn from(store: ModelStore) -> Self {
        store.custom.into_iter().map(|m| m.card).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_finds_and_removes_custom_models() {
        let mut store = ModelStore::default();
        assert_eq!(store.save(None, ".model Red D(IS=1e-20)").unwrap(), "Red");
        assert_eq!(store.get("RED").unwrap().name, "Red");
        assert_eq!(store.get("1n4148").unwrap().name, "1N4148");

        // Editing can change the card, the case of the name, or the name.
        store.save(Some("Red"), ".model RED D(IS=2e-20)").unwrap();
        store.save(Some("red"), ".model Led D(IS=2e-20)").unwrap();
        assert!(store.get("red").is_none());
        assert_eq!(store.custom().len(), 1);

        store.remove("LED");
        store.remove("1N4148");
        assert!(store.is_empty());
        assert!(store.get("1N4148").is_some());
    }

    #[test]
    fn names_cannot_collide() {
        let mut store = ModelStore::default();
        store.save(None, ".model A D(IS=1n)").unwrap();
        store.save(None, ".model B D(IS=1n)").unwrap();
        let before = store.clone();
        for (replacing, card, expected) in [
            (
                None,
                ".model 1n4148 D(IS=1n)",
                ModelError::Reserved("1n4148".into()),
            ),
            (None, ".model a D(IS=1n)", ModelError::Duplicate("a".into())),
            (
                Some("B"),
                ".model A D(IS=1n)",
                ModelError::Duplicate("A".into()),
            ),
            (Some("B"), "", ModelError::Empty),
        ] {
            assert_eq!(store.save(replacing, card), Err(expected));
            assert_eq!(store, before);
        }
    }

    #[test]
    fn lists_only_compatible_models() {
        let mut store = ModelStore::default();
        store.save(None, ".model MyFet PMOS(VTO=-1)").unwrap();
        store.save(None, ".model MyNpn NPN(BF=50)").unwrap();
        let names = |kind| -> Vec<&str> { store.compatible(kind).map(|m| &*m.name).collect() };
        assert_eq!(names(ComponentKind::Pmos), ["IRF9540", "MyFet"]);
        assert_eq!(names(ComponentKind::Npn), ["2N3904", "MyNpn"]);
        assert!(names(ComponentKind::Resistor).is_empty());
    }

    #[test]
    fn copies_get_free_names() {
        let mut store = ModelStore::default();
        assert_eq!(store.free_name("2N3904"), "2N3904_2");
        let copy = builtin("2N3904").unwrap().renamed("2N3904_2");
        store.save(None, &copy).unwrap();
        assert_eq!(store.free_name("2N3904"), "2N3904_3");
        assert_eq!(
            store.get("2N3904_2").unwrap().card.replace("_2", ""),
            builtin("2N3904").unwrap().card
        );
    }

    #[test]
    fn json_is_a_list_of_cards_checked_on_load() {
        let mut store = ModelStore::default();
        store.save(None, ".model A D(IS=1n\n+ RS=1)").unwrap();
        let json = serde_json::to_string(&store).unwrap();
        assert_eq!(json, r#"[".model A D(IS=1n\n+ RS=1)"]"#);
        assert_eq!(serde_json::from_str::<ModelStore>(&json).unwrap(), store);

        for bad in [
            r#"[".model A D(IS=1n)\n.control"]"#,
            r#"[".model 1N4148 D(IS=1n)"]"#,
        ] {
            assert!(serde_json::from_str::<ModelStore>(bad).is_err(), "{bad}");
        }
    }
}
