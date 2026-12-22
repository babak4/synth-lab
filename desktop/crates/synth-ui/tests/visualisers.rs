//! Visualiser and plot tests (plan R5.2 and R5.3), the egui counterpart of the JS visualiser
//! specs: each canvas is an accessibility node with its JS name, the clip latch resets on click,
//! repaints are requested only while audio runs, and the plots draw with no voices.

use std::f64::consts::TAU;

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use synth_core::contracts::engine::{AnalyserLike, EnvPosition, EnvStage, MeterReading, VoiceState};
use synth_core::params::{LfoShape, PatchParams};
use synth_ui::visualisers::{
    self, CLIP_LABEL, CLIPPED_LABEL, EnvKind, LFO_PLOT_LABEL, METER_LABEL, OutputInput, SCOPE_LABEL,
    SPECTRUM_LABEL,
};

const SR: f64 = 48000.0;

/// A 440 Hz sine with a matching spectral peak.
#[derive(Debug)]
struct Sine;

impl AnalyserLike for Sine {
    fn fft_size(&self) -> usize {
        2048
    }
    fn min_decibels(&self) -> f32 {
        -100.0
    }
    fn max_decibels(&self) -> f32 {
        -20.0
    }
    fn float_time_domain_data(&self, out: &mut [f32]) {
        for (i, s) in out.iter_mut().enumerate() {
            *s = (TAU * 440.0 * i as f64 / SR + 1.0).sin() as f32 * 0.8;
        }
    }
    fn float_frequency_data(&self, out: &mut [f32]) {
        let bin_hz = SR / 2.0 / out.len() as f64;
        out.fill(-100.0);
        out[(440.0 / bin_hz).round() as usize] = -25.0;
    }
}

#[derive(Debug, Default)]
struct Strip {
    meter: MeterReading,
    running: bool,
    resets: usize,
}

fn strip(state: Strip) -> Harness<'static, Strip> {
    Harness::builder().with_size(egui::vec2(440.0, 140.0)).build_ui_state(
        |ui, s: &mut Strip| {
            let input = OutputInput {
                analyser: &Sine,
                sample_rate: SR,
                meter: s.meter,
                held_hz: Some(440.0),
                a4: 440.0,
                animate: s.running,
            };
            if visualisers::output_strip(ui, &input).reset_clip {
                s.resets += 1;
                s.meter.clipped = false;
            }
        },
        state,
    )
}

#[test]
fn output_strip_names_scope_spectrum_and_meter() {
    let mut h =
        strip(Strip { meter: MeterReading { peak: 0.5, ..Default::default() }, ..Default::default() });
    h.run();
    let scope = h.get_by_role_and_label(Role::Image, SCOPE_LABEL).rect();
    let spectrum = h.get_by_role_and_label(Role::Image, SPECTRUM_LABEL).rect();
    let meter = h.get_by_role_and_label(Role::Meter, METER_LABEL);
    assert!(scope.right() <= spectrum.left(), "scope beside the spectrum");
    assert!(spectrum.right() <= meter.rect().left(), "meter on the right");
    assert!(meter.rect().right() <= 440.5, "strip fits the 440 px zone");
    let n = meter.accesskit_node();
    assert_eq!(n.numeric_value(), Some(-6.0));
    assert_eq!(n.value().as_deref(), Some("-6 dB"));
    assert_eq!(n.min_numeric_value(), Some(-60.0));
    assert_eq!(n.max_numeric_value(), Some(0.0));
    h.get_by_role_and_label(Role::Button, CLIP_LABEL);
}

#[test]
fn clip_latch_lights_and_resets_when_clicked() {
    let mut h = strip(Strip {
        meter: MeterReading { peak: 1.2, clipped: true, ..Default::default() },
        ..Default::default()
    });
    h.run();
    h.get_by_role_and_label(Role::Button, CLIPPED_LABEL).click();
    h.run();
    assert_eq!(h.state().resets, 1);
    h.get_by_role_and_label(Role::Button, CLIP_LABEL);
    assert!(h.query_by_label(CLIPPED_LABEL).is_none());
}

#[test]
fn repaints_are_requested_only_while_audio_runs() {
    let mut idle = strip(Strip::default());
    assert!(idle.try_run().is_ok(), "audio off: frames stop");
    let mut running = strip(Strip { running: true, ..Default::default() });
    assert!(running.try_run().is_err(), "audio on: every frame asks for the next");
}

#[test]
fn meter_keeps_its_ballistics_between_frames() {
    let mut h = Harness::new_ui_state(
        |ui, peak: &mut f32| {
            visualisers::meter(ui, MeterReading { peak: *peak, ..Default::default() }, 0.5);
        },
        1.0,
    );
    h.run();
    let level = |h: &Harness<'_, f32>| {
        h.get_by_role_and_label(Role::Meter, METER_LABEL).accesskit_node().numeric_value()
    };
    assert_eq!(level(&h), Some(0.0));
    *h.state_mut() = 0.0;
    h.step();
    assert_eq!(level(&h), Some(-12.0), "falls 24 dB/s for half a second");
}

#[test]
fn scope_and_spectrum_draw_alone_and_with_an_empty_analyser() {
    #[derive(Debug)]
    struct Empty;
    impl AnalyserLike for Empty {
        fn fft_size(&self) -> usize {
            0
        }
        fn min_decibels(&self) -> f32 {
            -100.0
        }
        fn max_decibels(&self) -> f32 {
            -20.0
        }
        fn float_time_domain_data(&self, _: &mut [f32]) {}
        fn float_frequency_data(&self, _: &mut [f32]) {}
    }
    for analyser in [&Sine as &dyn AnalyserLike, &Empty] {
        let mut h = Harness::new_ui(move |ui| {
            visualisers::scope(ui, analyser, SR, None);
            visualisers::spectrum(ui, analyser, SR, 440.0);
        });
        h.run();
        assert_eq!(h.get_by_role_and_label(Role::Image, SCOPE_LABEL).rect().width(), 140.0);
        assert_eq!(h.get_by_role_and_label(Role::Image, SPECTRUM_LABEL).rect().width(), 220.0);
    }
}

fn env(stage: EnvStage, elapsed: f64, level: f64) -> EnvPosition {
    EnvPosition { stage, elapsed, level }
}

fn voices() -> Vec<VoiceState> {
    (0..6)
        .map(|i| VoiceState {
            id: i,
            pitch: 60 + i as u8,
            velocity: 100,
            held: i % 2 == 0,
            amp: env(EnvStage::Decay, 0.1, 0.7),
            filter: env(EnvStage::Release, 0.2, 0.3),
            lfo_phase: 0.25,
        })
        .collect()
}

fn plots(voices: Vec<VoiceState>) -> Harness<'static> {
    let params = PatchParams { filter_env_amount: 0.5, ..PatchParams::default() };
    let mut h = Harness::new_ui(move |ui| {
        visualisers::envelope_plot(ui, EnvKind::Amp, &params, &voices);
        visualisers::envelope_plot(ui, EnvKind::Filter, &params, &voices);
        visualisers::filter_plot(ui, &params, &voices, 0.3, SR);
        visualisers::lfo_plot(ui, LfoShape::Triangle, 1.4);
    });
    h.run();
    h
}

#[test]
fn plots_are_named_images_with_and_without_voices() {
    let label = visualisers::filter_plot_label(&PatchParams::default());
    for v in [Vec::new(), voices()] {
        let h = plots(v);
        for name in ["Amp envelope shape", "Filter envelope shape", label.as_str(), LFO_PLOT_LABEL] {
            let node = h.get_by_role_and_label(Role::Image, name);
            assert!(node.rect().width() > 0.0 && node.rect().height() > 0.0, "{name}");
        }
    }
    assert!(label.starts_with("Filter response: Low-pass at "), "{label}");
}
