//! Multi-line text editors. Enter adds a line in them, so dialogs open at the
//! same time must not take it as "OK".

/// The model card in the Models window.
pub const MODEL_CARD: &str = "model_card_editor";
/// Extra SPICE directives in the Simulate dialog.
pub const DIRECTIVES: &str = "directives_editor";

pub fn id(name: &str) -> egui::Id {
    egui::Id::new(name)
}

/// Whether Enter was pressed outside every multi-line editor.
pub fn confirm_pressed(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.key_pressed(egui::Key::Enter))
        && ![MODEL_CARD, DIRECTIVES]
            .iter()
            .any(|name| ctx.memory(|m| m.has_focus(id(name))))
}
