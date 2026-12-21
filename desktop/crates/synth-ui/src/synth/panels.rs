//! The controls of each section (ports `src/ui/synth/Param.tsx`, `OscillatorsPanel.tsx`,
//! `MixerPanel.tsx`, `FilterPanel.tsx`, `EnvelopePanel.tsx`, `LfoPanel.tsx`, `VoicingPanel.tsx` and
//! `EffectsPanel.tsx`).
//!
//! The patch is read-only here: every control edits a copy of its value and a change is recorded
//! as an edit for the app to apply.

use egui::{Align, Layout, Response, Role, Sense, Stroke, Ui, UiBuilder};
use synth_core::params::{ParamId, ParamValue, PatchParams, SectionId};

use crate::kit::{EnumVariant, ParamControl, Slider};
use crate::theme::{self, font, space};

use super::PanelOutput;

/// Read-only patch in, edits out: what every section's controls draw against.
pub(super) struct Controls<'p> {
    pub params: &'p PatchParams,
    pub out: PanelOutput,
}

impl Controls<'_> {
    fn value(&self, id: ParamId) -> ParamValue {
        self.params.get(id).unwrap_or_else(|| id.def().default_value())
    }

    /// A registry control bound to the patch (the JS `Param`).
    fn param(&mut self, ui: &mut Ui, id: ParamId) {
        self.param_with(ui, id, None, false);
    }

    fn param_with(&mut self, ui: &mut Ui, id: ParamId, variant: Option<EnumVariant>, disabled: bool) {
        let before = self.value(id);
        let mut value = before;
        let mut control = ParamControl::new(id, &mut value).disabled(disabled);
        if let Some(variant) = variant {
            control = control.variant(variant);
        }
        // A zero-height slot: the segmented control centres its buttons in the height it is
        // given, which in a stretched section would be the whole column.
        let slot = egui::vec2(ui.available_width(), 0.0);
        let response = ui
            .push_id(id.id(), |ui| {
                ui.allocate_ui_with_layout(slot, Layout::top_down(Align::Min), |ui| ui.add(control)).inner
            })
            .inner;
        self.record(id, before, value, &response);
    }

    /// A horizontal level slider (the JS mixer uses vertical ones; the kit has no vertical slider).
    fn level(&mut self, ui: &mut Ui, id: ParamId) {
        let before = self.value(id);
        let ParamValue::Number(mut v) = before else { return };
        let response = ui.push_id(id.id(), |ui| ui.add(Slider::new(id, &mut v))).inner;
        crate::kit::note_focused_help(ui, &response, id.def().help_id);
        self.record(id, before, ParamValue::Number(v), &response);
    }

    fn record(&mut self, id: ParamId, before: ParamValue, after: ParamValue, response: &Response) {
        if after != before {
            self.out.edits.push((id, after));
        }
        if response.drag_stopped() {
            self.out.gesture_ended = true;
        }
    }

    fn is(&self, id: ParamId, value: &str) -> bool {
        matches!(self.value(id), ParamValue::Enum(v) if v == value)
    }

    fn on(&self, id: ParamId) -> bool {
        self.value(id) == ParamValue::Bool(true)
    }
}

/// Draws the controls of `section`.
pub(super) fn section_controls(ui: &mut Ui, section: SectionId, c: &mut Controls<'_>) {
    use ParamId as P;
    match section {
        SectionId::Oscillators => oscillators(ui, c),
        SectionId::Mixer => {
            ui.vertical(|ui| {
                for id in [P::MixOscA, P::MixOscB, P::MixSub, P::MixNoise] {
                    c.level(ui, id);
                }
            });
        }
        SectionId::Filter => {
            c.param_with(ui, P::FilterType, Some(EnumVariant::Segmented), false);
            knob_row(ui, |ui| {
                for id in [P::FilterCutoff, P::FilterResonance, P::FilterEnvAmount, P::FilterKeyTracking] {
                    c.param(ui, id);
                }
            });
        }
        SectionId::AmpEnv => knob_row(ui, |ui| {
            for id in [P::AmpEnvAttack, P::AmpEnvDecay, P::AmpEnvSustain, P::AmpEnvRelease, P::AmpEnvVelocity]
            {
                c.param(ui, id);
            }
        }),
        SectionId::FilterEnv => knob_row(ui, |ui| {
            for id in [
                P::FilterEnvAttack,
                P::FilterEnvDecay,
                P::FilterEnvSustain,
                P::FilterEnvRelease,
                P::FilterEnvVelocity,
            ] {
                c.param(ui, id);
            }
        }),
        SectionId::Lfo => {
            c.param(ui, P::LfoShape);
            knob_row(ui, |ui| {
                // Free rate in Hz, or a note division when synced to the project tempo.
                if c.on(P::LfoSync) {
                    c.param_with(ui, P::LfoDivision, Some(EnumVariant::Select), false);
                } else {
                    c.param(ui, P::LfoRate);
                }
                c.param(ui, P::LfoDepth);
            });
            row(ui, |ui| {
                c.param(ui, P::LfoSync);
                c.param(ui, P::LfoRetrigger);
            });
            c.param_with(ui, P::LfoDestination, Some(EnumVariant::Segmented), false);
        }
        SectionId::Voicing => {
            c.param_with(ui, P::VoiceMode, Some(EnumVariant::Segmented), false);
            knob_row(ui, |ui| {
                for id in [P::VoiceCount, P::VoiceGlide, P::MasterTune] {
                    c.param(ui, id);
                }
            });
        }
        SectionId::Distortion => {
            c.param(ui, P::DistOn);
            knob_row(ui, |ui| {
                for id in [P::DistDrive, P::DistTone, P::DistMix] {
                    c.param(ui, id);
                }
            });
        }
        SectionId::Delay => {
            row(ui, |ui| {
                for id in [P::DelayOn, P::DelaySync, P::DelayPingpong] {
                    c.param(ui, id);
                }
            });
            knob_row(ui, |ui| {
                if c.on(P::DelaySync) {
                    c.param_with(ui, P::DelayDivision, Some(EnumVariant::Select), false);
                } else {
                    c.param(ui, P::DelayTime);
                }
                c.param(ui, P::DelayFeedback);
                c.param(ui, P::DelayMix);
            });
        }
        SectionId::Reverb => {
            c.param(ui, P::ReverbOn);
            c.param_with(ui, P::ReverbSize, Some(EnumVariant::Segmented), false);
            knob_row(ui, |ui| c.param(ui, P::ReverbMix));
        }
        // Pinned elsewhere: master volume in the top bar, keyboard settings in the keyboard zone.
        SectionId::Master | SectionId::Keyboard => {}
    }
}

/// Oscillators A and B and the sub oscillator side by side, separated by thin rules.
fn oscillators(ui: &mut Ui, c: &mut Controls<'_>) {
    use ParamId as P;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = space::L;
        let a = [P::OscAWaveform, P::OscAOctave, P::OscASemitone, P::OscAFine, P::OscAPulseWidth];
        let b = [P::OscBWaveform, P::OscBOctave, P::OscBSemitone, P::OscBFine, P::OscBPulseWidth];
        let mut rules = Vec::new();
        for (title, name, ids) in [("A", "Oscillator A", a), ("B", "Oscillator B", b)] {
            let response = group(ui, name, title, |ui| {
                let [wave, octave, semitone, fine, pulse_width] = ids;
                c.param_with(ui, wave, Some(EnumVariant::Segmented), false);
                knob_row(ui, |ui| {
                    c.param(ui, octave);
                    c.param(ui, semitone);
                    c.param(ui, fine);
                    // Pulse width only means something for a pulse wave; 50% is a square.
                    let pulse = c.is(wave, "pulse");
                    c.param_with(ui, pulse_width, None, !pulse);
                });
            });
            rules.push(response.rect.right() + space::L / 2.0);
        }
        group(ui, "Sub oscillator", "Sub", |ui| {
            c.param_with(ui, P::SubWaveform, Some(EnumVariant::Segmented), false);
            knob_row(ui, |ui| c.param(ui, P::SubOctave));
        });
        let rect = ui.min_rect();
        let colour = theme::palette(ui.ctx()).surface_2;
        for x in rules {
            ui.painter().vline(x, rect.y_range(), Stroke::new(1.0, colour));
        }
    });
}

/// A named group (accesskit `Group`) with a small painted title.
fn group(ui: &mut Ui, name: &'static str, title: &str, add: impl FnOnce(&mut Ui)) -> Response {
    let builder = UiBuilder::new()
        .id_salt(name)
        .layout(Layout::top_down(Align::Min))
        .accessibility_role(Role::Group)
        .accessibility_label(name);
    let response = ui
        .scope_builder(builder, |ui| {
            ui.spacing_mut().item_spacing.y = space::S;
            let p = theme::palette(ui.ctx());
            let galley = ui.painter().layout_no_wrap(
                title.to_uppercase(),
                egui::FontId::proportional(font::SMALL),
                p.text_muted,
            );
            let (rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
            ui.painter().galley(rect.min, galley, p.text_muted);
            add(ui);
        })
        .response;
    super::section::set_bounds(ui, &response);
    response
}

/// Knobs side by side, tops aligned.
fn knob_row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = space::S;
        add(ui);
    });
}

/// Toggles in a line.
fn row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::M;
        add(ui);
    });
}
