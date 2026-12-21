//! Picks the right control for a registry parameter (ports `src/ui/components/ParamControl.tsx`).
//! Specific panels may use the widgets directly.

use egui::{Response, Ui, Widget};
use synth_core::params::{ParamId, ParamKind, ParamValue};

use super::{Knob, Segmented, Select, Toggle};

/// Enum options up to this many show as [`Segmented`], more as [`Select`].
pub const SEGMENTED_MAX: usize = 5;

/// How an enum parameter is shown; by default it depends on the number of options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnumVariant {
    Segmented,
    Select,
}

/// A knob for a continuous parameter, a toggle for a bool, a segmented control or select for an
/// enum. A value of the wrong type is replaced by the parameter's default.
#[derive(Debug)]
#[must_use = "add it with `ui.add`"]
pub struct ParamControl<'a> {
    param: ParamId,
    value: &'a mut ParamValue,
    variant: Option<EnumVariant>,
    disabled: bool,
}

impl<'a> ParamControl<'a> {
    pub fn new(param: ParamId, value: &'a mut ParamValue) -> Self {
        Self { param, value, variant: None, disabled: false }
    }

    /// Forces the segmented or select form of an enum control.
    pub fn variant(mut self, variant: EnumVariant) -> Self {
        self.variant = Some(variant);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Widget for ParamControl<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let Self { param, value, variant, disabled } = self;
        let def = param.def();
        let (response, new) = match def.kind {
            ParamKind::Continuous(c) => {
                let mut v = if let ParamValue::Number(n) = *value { n } else { c.default };
                (ui.add(Knob::new(param, &mut v).disabled(disabled)), ParamValue::Number(v))
            }
            ParamKind::Bool { default } => {
                let mut v = if let ParamValue::Bool(b) = *value { b } else { default };
                (ui.add(Toggle::new(param, &mut v).disabled(disabled)), ParamValue::Bool(v))
            }
            ParamKind::Enum { options, default } => {
                let mut v = if let ParamValue::Enum(s) = *value { s } else { default };
                let segmented =
                    variant.map_or(options.len() <= SEGMENTED_MAX, |v| v == EnumVariant::Segmented);
                let response = if segmented {
                    ui.add(Segmented::new(param, &mut v).disabled(disabled))
                } else {
                    ui.add(Select::new(param, &mut v).disabled(disabled))
                };
                (response, ParamValue::Enum(v))
            }
        };
        *value = new;
        super::note_focused_help(ui, &response, def.help_id);
        super::outline_if_described(ui, response.rect, def.help_id);
        response
    }
}
