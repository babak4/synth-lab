//! A drop-down for enum parameters with many options (ports `src/ui/components/Select.tsx`).
//!
//! Like a native `<select>`, arrows, Home and End change the value while the closed box has focus.

use egui::{Key, Response, Ui, Widget};
use synth_core::params::{ParamDef, ParamId, ParamKind};

use super::logic::segment_index;
use crate::theme::space;

/// A combo box listing the registry options, named by the parameter's label.
#[derive(Debug)]
#[must_use = "add it with `ui.add`"]
pub struct Select<'a> {
    def: &'static ParamDef,
    value: &'a mut &'static str,
    help: bool,
    disabled: bool,
}

impl<'a> Select<'a> {
    /// Panics if `param` is not an enum parameter.
    pub fn new(param: ParamId, value: &'a mut &'static str) -> Self {
        let def = param.def();
        assert!(matches!(def.kind, ParamKind::Enum { .. }), "{param} is not an enum parameter");
        Self { def, value, help: true, disabled: false }
    }

    /// Hides the help button, when the parent already provides one.
    pub fn no_help(mut self) -> Self {
        self.help = false;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Widget for Select<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let Self { def, value, help, disabled } = self;
        let ParamKind::Enum { options, .. } = def.kind else { unreachable!("checked in new") };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = space::XS;
            super::caption(
                ui,
                def.short_label.unwrap_or(def.label),
                help.then_some((def.help_id, def.label)),
            );
            ui.add_enabled_ui(!disabled, |ui| {
                let before = *value;
                let selected_text = def.option(value).map_or(*value, |o| o.label);
                let inner = egui::ComboBox::from_id_salt((def.id, "select"))
                    .selected_text(selected_text)
                    .show_ui(ui, |ui| {
                        for o in options {
                            ui.selectable_value(value, o.value, o.label);
                        }
                        super::reveal_focused(ui);
                    });
                let open = inner.inner.is_some();
                let mut response = inner.response.accessible_name(def.label);
                if response.has_focus() && !open {
                    super::lock_arrows(ui, &response);
                    let keys = super::take_keys(ui, |k| {
                        matches!(k, Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End)
                    });
                    for (key, _) in keys {
                        let current = options.iter().position(|o| o.value == *value).unwrap_or(0);
                        if let Some(j) = segment_index(current, options.len(), key) {
                            *value = options[j].value;
                        }
                    }
                }
                if *value != before {
                    response.mark_changed();
                }
                response
            })
            .inner
        })
        .inner
    }
}
