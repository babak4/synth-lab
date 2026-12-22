//! The number under a knob or slider (ports `src/ui/components/NumericReadout.tsx`, plan T2.6).
//!
//! Click it, or press Enter on its knob or slider (which calls [`NumericReadout::edit`]), to type
//! an exact value with units: "2.5k", "300 ms", "-12 dB". Enter or clicking away commits, Esc
//! cancels. A value that cannot be read keeps the field open with a message; a value out of range
//! is clamped, exactly as dragging would. While the field has focus egui reports
//! `wants_keyboard_input`, so the keyboard player and shortcuts leave the keys alone.

use egui::text::{CCursor, CCursorRange};
use egui::{
    Context, CornerRadius, FontId, Id, Key, Response, Role, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2,
    Widget, WidgetInfo, accesskit,
};
use synth_core::params::{ParamDef, ParamId, ParamValue, scale::format_value};

use super::logic::parse_typed;
use crate::theme::{self, font, radius};

#[derive(Debug, Clone, Default)]
#[expect(clippy::struct_excessive_bools, reason = "independent one-frame flags")]
struct EditState {
    /// Set by [`NumericReadout::edit`]; the readout opens on its next show.
    pending: bool,
    open: bool,
    /// The field was just opened: focus it and select its text.
    fresh: bool,
    draft: String,
    error: Option<String>,
    /// Give the focus back to the readout button after Enter or Esc.
    refocus: bool,
}

fn load(ctx: &Context, id: Id) -> EditState {
    ctx.data_mut(|d| d.get_temp::<EditState>(id)).unwrap_or_default()
}

/// A readout and typed-value editor for a continuous parameter.
#[derive(Debug)]
#[must_use = "add it with `ui.add`"]
pub struct NumericReadout<'a> {
    def: &'static ParamDef,
    value: &'a mut f64,
    id: Option<Id>,
    disabled: bool,
}

impl<'a> NumericReadout<'a> {
    /// Panics if `param` is not continuous.
    pub fn new(param: ParamId, value: &'a mut f64) -> Self {
        let def = param.def();
        assert!(def.continuous().is_some(), "{param} is not a continuous parameter");
        Self { def, value, id: None, disabled: false }
    }

    /// The id to open it with [`Self::edit`]; defaults to one derived from the parameter.
    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Opens the editor of the readout with this id the next time it is shown.
    pub fn edit(ctx: &Context, id: Id) {
        ctx.data_mut(|d| d.get_temp_mut_or_default::<EditState>(id).pending = true);
        ctx.request_repaint();
    }
}

impl Widget for NumericReadout<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let Self { def, value, id, disabled } = self;
        let c = def.continuous().expect("checked in new");
        let id = id.unwrap_or_else(|| ui.make_persistent_id((def.id, "readout")));
        let ctx = ui.ctx().clone();
        let enabled = ui.is_enabled() && !disabled;
        let text = format_value(def, ParamValue::Number(*value));
        let p = theme::palette(&ctx);

        let mut st = load(&ctx, id);
        if std::mem::take(&mut st.pending) && enabled {
            st = EditState { open: true, fresh: true, draft: text.clone(), ..EditState::default() };
        }
        let mut changed = false;

        let mut response = if st.open {
            let field_id = id.with("field");
            let response = ui
                .add(
                    TextEdit::singleline(&mut st.draft)
                        .id(field_id)
                        .desired_width(72.0)
                        .font(FontId::proportional(font::LABEL)),
                )
                .accessible_name(format!("{} value", def.label));
            if std::mem::take(&mut st.fresh) {
                response.request_focus();
                let mut state = TextEdit::load_state(&ctx, field_id).unwrap_or_default();
                let all = CCursorRange::two(CCursor::new(0), CCursor::new(st.draft.chars().count()));
                state.cursor.set_char_range(Some(all));
                state.store(&ctx, field_id);
            }
            if response.changed() {
                st.error = None;
            }
            if response.lost_focus() {
                let (enter, escape) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
                if escape {
                    st = EditState { refocus: true, ..EditState::default() };
                } else {
                    match parse_typed(c, &st.draft) {
                        Ok(parsed) => {
                            if parsed.value != *value {
                                *value = parsed.value;
                                changed = true;
                            }
                            st = EditState { refocus: enter, ..EditState::default() };
                        }
                        // Enter on an unreadable value keeps the field open with the message.
                        Err(e) if enter => {
                            st.error = Some(e.0);
                            response.request_focus();
                        }
                        // Clicking away drops it rather than trapping the focus.
                        Err(_) => st = EditState::default(),
                    }
                }
                ctx.request_repaint();
            }
            if let Some(error) = &st.error {
                ctx.accesskit_node_builder(field_id, |b| b.set_invalid(accesskit::Invalid::True));
                let alert = ui.label(egui::RichText::new(error).size(font::SMALL).color(p.danger));
                super::live_polite(ui, &alert);
                ctx.accesskit_node_builder(alert.id, |b| {
                    b.set_role(Role::Alert);
                    // Only a label's value is read as its name; an alert needs one of its own.
                    b.set_label(error.as_str());
                });
            }
            response
        } else {
            let galley = ui.painter().layout_no_wrap(text.clone(), FontId::proportional(font::LABEL), p.text);
            let size = Vec2::new(galley.size().x.max(48.0), galley.size().y) + Vec2::new(8.0, 2.0);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let sense = if enabled { Sense::click() } else { Sense::hover() };
            let response = ui.interact(rect, id, sense);
            if response.clicked() {
                st = EditState { open: true, fresh: true, draft: text.clone(), ..EditState::default() };
                ctx.request_repaint();
            }
            if std::mem::take(&mut st.refocus) {
                response.request_focus();
            }
            if ui.is_rect_visible(rect) {
                if response.hovered() && enabled {
                    ui.painter().rect_stroke(
                        rect,
                        CornerRadius::same(radius::SMALL),
                        Stroke::new(1.0, p.border),
                        StrokeKind::Inside,
                    );
                }
                let colour = if enabled { p.text } else { p.text_muted };
                ui.painter().galley(rect.center() - galley.size() / 2.0, galley, colour);
                super::paint_focus(ui, &response, rect, radius::SMALL);
            }
            let name = format!("Edit {} value. Currently {text}", def.label);
            response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &name));
            response
        };

        ctx.data_mut(|d| d.insert_temp(id, st));
        // `changed()` means the value changed, not that the draft text did.
        response.flags.set(egui::response::Flags::CHANGED, changed);
        response
    }
}
