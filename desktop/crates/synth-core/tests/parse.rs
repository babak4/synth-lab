//! Typed-value parsing (ports `src/core/params/parse.test.ts` case for case).

use synth_core::params::parse::{Parsed, parse_value};
use synth_core::params::scale::{format_value, norm_to_value, value_to_norm};
use synth_core::params::{Continuous, ParamId, ParamValue, REGISTRY};

fn def(id: ParamId) -> &'static Continuous {
    id.def().continuous().expect("continuous parameter")
}

fn ok(id: ParamId, text: &str) -> f64 {
    parse_value(def(id), text).unwrap_or_else(|e| panic!("\"{text}\" rejected: {e}")).value
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-6, "{a} is not close to {b}");
}

fn rejects(id: ParamId, text: &str) -> String {
    match parse_value(def(id), text) {
        Ok(p) => panic!("\"{text}\" should be rejected, got {p:?}"),
        Err(e) => e.to_string(),
    }
}

use ParamId::*;

#[test]
fn frequencies() {
    close(ok(FilterCutoff, "2.5k"), 2500.0);
    assert_eq!(ok(FilterCutoff, "2500"), 2500.0);
    assert_eq!(ok(FilterCutoff, "8 kHz"), 8000.0);
    assert_eq!(ok(FilterCutoff, "440hz"), 440.0);
    assert_eq!(ok(MasterTune, "442"), 442.0);
}

#[test]
fn times_in_ms_and_s_and_a_bare_number_above_the_range_is_milliseconds() {
    close(ok(AmpEnvAttack, "300 ms"), 0.3);
    close(ok(AmpEnvAttack, "0.3 s"), 0.3);
    close(ok(AmpEnvAttack, "0.3"), 0.3);
    assert_eq!(ok(AmpEnvAttack, "2"), 2.0);
    close(ok(AmpEnvAttack, "300"), 0.3); // 300 > max (5 s) so milliseconds
    close(ok(DelayTime, "250"), 0.25);
    close(ok(VoiceGlide, "120 ms"), 0.12);
}

#[test]
fn percentages_bare_numbers_are_percent_as_displayed() {
    close(ok(MixOscA, "50"), 0.5);
    close(ok(MixOscA, "50%"), 0.5);
    close(ok(FilterEnvAmount, "-25%"), -0.25);
    assert_eq!(ok(FilterEnvAmount, "+100"), 1.0);
}

#[test]
fn decibels_including_the_typographic_minus_and_silence() {
    assert_eq!(ok(MasterVolume, "-12"), -12.0);
    assert_eq!(ok(MasterVolume, "−6.0 dB"), -6.0);
    assert_eq!(ok(MasterVolume, "-inf"), -60.0);
    assert_eq!(ok(MasterVolume, "−∞ dB"), -60.0);
    assert_eq!(ok(DistDrive, "24 dB"), 24.0);
}

#[test]
fn pitch_units_q_voices_velocity() {
    assert_eq!(ok(OscAFine, "-12 cents"), -12.0);
    assert_eq!(ok(OscAFine, "+7"), 7.0);
    assert_eq!(ok(OscASemitone, "+3 st"), 3.0);
    assert_eq!(ok(OscAOctave, "-1 oct"), -1.0);
    assert_eq!(ok(FilterResonance, "Q 4"), 4.0);
    assert_eq!(ok(VoiceCount, "4 voices"), 4.0);
    assert_eq!(ok(KbdVelocity, "100"), 100.0);
}

#[test]
fn tolerant_of_case_spacing_and_thousands_separators() {
    close(ok(FilterCutoff, "  2.5 K "), 2500.0);
    assert_eq!(ok(FilterCutoff, "1,200 Hz"), 1200.0);
    close(ok(FilterCutoff, ".5k"), 500.0);
}

#[test]
fn clamps_to_the_range_and_says_it_did() {
    assert_eq!(parse_value(def(FilterCutoff), "99k"), Ok(Parsed { value: 20000.0, clamped: true }));
    assert_eq!(parse_value(def(FilterCutoff), "1"), Ok(Parsed { value: 20.0, clamped: true }));
    assert!(!parse_value(def(FilterCutoff), "440").unwrap().clamped);
}

#[test]
fn snaps_stepped_controls_to_their_step() {
    assert_eq!(ok(OscAOctave, "1.6"), 2.0);
    assert_eq!(ok(VoiceCount, "3.4"), 3.0);
    assert_eq!(ok(FilterKeyTracking, "30"), 0.5); // 30% snaps to the nearest of 0, 50, 100
    assert_eq!(ok(MasterTune, "441.4"), 441.0);
}

#[test]
fn rejects_empty_words_and_numbers_with_the_wrong_unit() {
    assert!(rejects(FilterCutoff, "").contains("frequency"));
    rejects(FilterCutoff, "loud");
    rejects(FilterCutoff, "300 ms");
    rejects(AmpEnvAttack, "300 Hz");
    rejects(MixOscA, "5 dB");
    rejects(MasterVolume, "12 st");
    rejects(FilterCutoff, "1.2.3");
    rejects(FilterCutoff, "2.5 kk");
}

#[test]
fn rejects_nan_infinity_and_script() {
    for t in ["NaN", "Infinity", "1e999", "<script>", "2 +", "--3"] {
        rejects(FilterCutoff, t);
    }
}

#[test]
fn the_error_says_what_to_type_for_that_control() {
    assert!(rejects(AmpEnvAttack, "x").contains("300 ms"));
    assert!(rejects(MasterVolume, "x").contains("decibels"));
    assert!(rejects(MixOscA, "x").contains("50%"));
}

#[test]
fn what_the_readout_shows_can_be_typed_back_for_every_continuous_control() {
    let continuous: Vec<_> = REGISTRY.iter().filter_map(|d| d.continuous().map(|c| (d, c))).collect();
    assert!(continuous.len() > 40);

    for (d, c) in continuous {
        // The readout rounds to about 3 significant figures, or to a whole percent, so the trip back
        // can differ by display precision: half a percent of the range, half a point, or one step.
        let pct = if c.unit == synth_core::params::Unit::Percent { 0.005 } else { 0.0 };
        let tolerance = c.step.max(0.005 * (c.max - c.min)).max(pct) + 1e-9;
        let mut samples = vec![c.min, c.default, c.max];
        samples.extend([0.1, 0.25, 0.5, 0.75, 0.9].map(|n| norm_to_value(c, n)));
        for v in samples {
            let shown = format_value(d, ParamValue::Number(v));
            let back = parse_value(c, &shown)
                .unwrap_or_else(|e| panic!("\"{shown}\" ({}={v}) was rejected: {e}", d.id));
            assert!(
                (back.value - v).abs() <= tolerance,
                "{}: \"{shown}\" came back as {}, wanted {v}",
                d.id,
                back.value
            );
            assert!(value_to_norm(c, back.value) >= 0.0);
        }
    }
}
