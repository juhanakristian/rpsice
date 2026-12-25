//! View → Models…: browse the bundled models and edit the project's own.

use rspice::models::{DeviceModel, ModelStore, builtins};
use rspice::schematic::Schematic;

/// Starting text of a new model.
const NEW_CARD: &str = ".model MyDiode D(IS=1n RS=1)";

/// Id of the card text editor. Enter adds a line there, so other windows
/// must not take it as "OK".
pub fn card_editor_id() -> egui::Id {
    egui::Id::new("model_card_editor")
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Selection {
    /// A saved model, bundled or custom.
    Existing(String),
    /// A draft that hasn't been saved yet.
    New,
}

#[derive(Default)]
pub struct ModelsWindow {
    open: bool,
    selection: Option<Selection>,
    draft: String,
}

impl ModelsWindow {
    /// Show the window, with model `name` selected if it exists. An unsaved
    /// draft stays in place.
    pub fn open(&mut self, name: Option<&str>, store: &ModelStore) {
        self.open = true;
        if !self.is_draft_dirty(store)
            && let Some(model) = name.and_then(|name| store.get(name))
        {
            self.select(model);
        }
    }

    fn select(&mut self, model: &DeviceModel) {
        self.selection = Some(Selection::Existing(model.name.clone()));
        self.draft = model.card.clone();
    }

    fn start_new(&mut self, card: String) {
        self.selection = Some(Selection::New);
        self.draft = card;
    }

    /// Name of the custom model being edited.
    fn editing(&self) -> Option<&str> {
        match &self.selection {
            Some(Selection::Existing(name)) => Some(name),
            _ => None,
        }
    }

    fn is_draft_dirty(&self, store: &ModelStore) -> bool {
        match &self.selection {
            Some(Selection::New) => true,
            Some(Selection::Existing(name)) => store
                .get(name)
                .is_some_and(|model| model.card != self.draft.trim()),
            None => false,
        }
    }

    fn save(&mut self, store: &mut ModelStore) {
        if let Ok(name) = store.save(self.editing(), &self.draft)
            && let Some(model) = store.get(&name)
        {
            self.select(model);
        }
    }

    /// Drop the draft: back to the saved card, or to nothing for a new one.
    fn revert(&mut self, store: &ModelStore) {
        match self.editing().and_then(|name| store.get(name)) {
            Some(model) => self.select(model),
            None => self.selection = None,
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, store: &mut ModelStore, schematic: &Schematic) {
        // The selected model is gone after opening another project.
        if let Some(name) = self.editing()
            && store.get(name).is_none()
        {
            self.selection = None;
        }
        let mut open = self.open;
        egui::Window::new("Models")
            .open(&mut open)
            .default_size([640.0, 340.0])
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(170.0);
                        self.list(ui, store);
                    });
                    ui.separator();
                    ui.vertical(|ui| self.details(ui, store, schematic));
                });
            });
        self.open = open;
    }

    fn list(&mut self, ui: &mut egui::Ui, store: &ModelStore) {
        // Switching away would lose the draft.
        let dirty = self.is_draft_dirty(store);
        ui.add_enabled_ui(!dirty, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("model_list")
                .max_height(260.0)
                .show(ui, |ui| {
                    ui.strong("Bundled");
                    for model in builtins() {
                        self.list_entry(ui, model);
                    }
                    ui.add_space(6.0);
                    ui.strong("This project");
                    if store.is_empty() {
                        ui.weak("none yet");
                    }
                    for model in store.custom() {
                        self.list_entry(ui, model);
                    }
                });
            ui.add_space(6.0);
            if ui.button("New model").clicked() {
                self.start_new(NEW_CARD.to_string());
            }
        });
        if dirty {
            ui.weak("Save or discard your changes to pick another model.");
        }
    }

    fn list_entry(&mut self, ui: &mut egui::Ui, model: &DeviceModel) {
        let selected = self.editing() == Some(model.name.as_str());
        ui.horizontal(|ui| {
            if ui.selectable_label(selected, &model.name).clicked() {
                self.select(model);
            }
            ui.weak(model.kind.short_label());
        });
    }

    fn details(&mut self, ui: &mut egui::Ui, store: &mut ModelStore, schematic: &Schematic) {
        let Some(selection) = self.selection.clone() else {
            ui.label("Pick a model, or add your own by pasting a .model card.");
            return;
        };
        if let Selection::Existing(name) = &selection
            && let Some(model) = builtins().iter().find(|m| m.name == *name)
        {
            ui.strong(format!("{} · {}", model.name, model.kind.label()));
            ui.add(egui::Label::new(egui::RichText::new(&model.card).monospace()).selectable(true));
            ui.add_space(6.0);
            ui.weak("Bundled models are read-only.");
            if ui.button("Duplicate to edit").clicked() {
                self.start_new(model.renamed(&store.free_name(&model.name)));
            }
            return;
        }

        let editing = self.editing().map(str::to_string);
        let checked = store.check(editing.as_deref(), &self.draft);
        match &checked {
            Ok(model) => ui.strong(format!("{} · {}", model.name, model.kind.label())),
            Err(error) => ui.colored_label(ui.visuals().error_fg_color, error.to_string()),
        };
        egui::ScrollArea::vertical()
            .id_salt("model_card")
            .max_height(220.0)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.draft)
                        .id(card_editor_id())
                        .code_editor()
                        .desired_rows(8)
                        .desired_width(420.0),
                );
            });

        let users: Vec<&str> = schematic
            .components()
            .iter()
            .filter(|c| c.kind.is_nonlinear())
            .filter(|c| {
                editing
                    .as_deref()
                    .is_some_and(|name| c.model.trim().eq_ignore_ascii_case(name))
            })
            .map(|c| c.designator.as_str())
            .collect();
        if !users.is_empty() {
            ui.weak(format!("Used by {}", users.join(", ")));
            if let (Ok(model), Some(old)) = (&checked, &editing)
                && !model.name.eq_ignore_ascii_case(old)
            {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "After renaming, pick the new name in these parts.",
                );
            }
        }

        let dirty = self.is_draft_dirty(store);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(dirty && checked.is_ok(), egui::Button::new("Save"))
                .clicked()
            {
                self.save(store);
            }
            if ui
                .add_enabled(dirty, egui::Button::new("Discard changes"))
                .clicked()
            {
                self.revert(store);
            }
            if let (Some(name), false) = (&editing, dirty) {
                if ui.button("Duplicate").clicked()
                    && let Some(model) = store.get(name)
                {
                    self.start_new(model.renamed(&store.free_name(name)));
                }
                if ui.button("Delete").clicked() {
                    store.remove(name);
                    self.selection = None;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_edit_save_and_discard() {
        let mut store = ModelStore::default();
        let mut window = ModelsWindow::default();
        window.open(Some("1n4148"), &store);
        assert_eq!(window.editing(), Some("1N4148"));
        assert!(!window.is_draft_dirty(&store));

        window.start_new(store.get("1N4148").unwrap().renamed("Mine"));
        assert!(window.is_draft_dirty(&store));
        window.save(&mut store);
        assert_eq!(window.editing(), Some("Mine"));
        assert!(!window.is_draft_dirty(&store));

        // Saving an edit replaces the model, also under a new name.
        window.draft = ".model Other D(IS=1n)".to_string();
        window.save(&mut store);
        assert_eq!(store.custom().len(), 1);
        assert_eq!(window.editing(), Some("Other"));

        // An invalid draft isn't saved, survives reopening, and can be dropped.
        window.draft = ".model Other D(IS=1n".to_string();
        window.save(&mut store);
        window.open(Some("1N4148"), &store);
        assert_eq!(window.draft, ".model Other D(IS=1n");
        window.revert(&store);
        assert_eq!(window.draft, ".model Other D(IS=1n)");
    }

    #[test]
    fn new_draft_is_valid_and_can_be_discarded() {
        let store = ModelStore::default();
        let mut window = ModelsWindow::default();
        window.start_new(NEW_CARD.to_string());
        assert!(store.check(None, &window.draft).is_ok());
        window.revert(&store);
        assert_eq!(window.selection, None);
    }
}
