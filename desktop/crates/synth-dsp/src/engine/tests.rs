//! Ports `engine.audio.test.ts` and `voice/start-time.audio.test.ts`, plus allocator-level
//! behaviour heard through the engine (stealing, legato, glide, sample-accurate commands).

#![allow(clippy::many_single_char_names, clippy::large_types_passed_by_value)]

use synth_core::contracts::{EnvStage, Seconds};
use synth_core::params::{ParamId, ParamKind, ParamValue, PatchParams, VoiceMode, Waveform, WaveformOrOff};

use super::*;
use crate::measure::{
    dominant_frequency, find_clicks, first_above, peak, pitch_by_zero_crossings, rms, tone_amplitude,
};
use crate::render::{frames, mono, render_stereo};

const SR: f64 = 48_000.0;

fn s(t: f64) -> Seconds {
    Seconds(t)
}

/// The JS test patch: full sustain and an open filter.
fn patch() -> PatchParams {
    PatchParams { amp_env_sustain: 1.0, filter_cutoff: 20_000.0, ..PatchParams::default() }
}

fn sine() -> PatchParams {
    PatchParams { osc_a_waveform: Waveform::Sine, ..patch() }
}

/// Renders an engine built from `p` after `script` queued its commands.
fn run(seconds: f64, p: PatchParams, script: impl FnOnce(&mut Engine)) -> (Vec<f32>, Engine) {
    let mut e = Engine::new(&p, SR);
    script(&mut e);
    let (l, r) = render_stereo(seconds, SR, &mut e);
    assert_eq!(l.len(), r.len());
    (l, e)
}

fn at(t: f64) -> usize {
    frames(t, SR)
}

fn natural_step(hz: f64) -> f64 {
    2.0 * std::f64::consts::PI * hz / SR * VOICE_BUS_GAIN * 0.8 * 1.5
}

// ── parameter binding ──────────────────────────────────────────────────────────────────────

#[test]
fn every_patch_parameter_has_a_non_global_route_and_globals_do_not() {
    for &id in ParamId::ALL {
        assert_eq!(route_of(id) == Route::Global, !id.is_patch(), "{id}");
    }
}

#[test]
fn survives_every_parameter_at_every_extreme_while_a_chord_plays() {
    let p = PatchParams {
        osc_b_waveform: WaveformOrOff::Sawtooth,
        mix_osc_b: 0.5,
        mix_sub: 0.3,
        sub_waveform: synth_core::params::SubWaveform::Sine,
        ..patch()
    };
    let (l, e) = run(3.0, p, |e| {
        for n in [48, 55, 60, 64] {
            e.note_on(n, 100, s(0.0));
        }
        let mut t = 0.05;
        for &id in ParamId::PATCH {
            let def = id.def();
            let values: Vec<ParamValue> = match def.kind {
                ParamKind::Continuous(c) => {
                    vec![ParamValue::Number(c.min), ParamValue::Number(c.max), def.default_value()]
                }
                ParamKind::Enum { options, .. } => {
                    options.iter().map(|o| ParamValue::Enum(o.value)).collect()
                }
                ParamKind::Bool { .. } => vec![ParamValue::Bool(true), ParamValue::Bool(false)],
            };
            for v in values {
                e.set_param(id, v, s(t)).unwrap();
                t += 0.004;
            }
        }
        // Still playable after the sweep (mode changes had cleared the chord).
        e.note_on(69, 100, s(t));
    });
    assert!(e.voice_count() > 0);
    assert!(l.iter().all(|v| v.is_finite()));
    assert!(peak(&l) < 40.0);
}

#[test]
fn global_and_invalid_values_are_refused() {
    let mut e = Engine::new(&patch(), SR);
    assert!(e.set_param(ParamId::MasterVolume, ParamValue::Number(-6.0), s(0.0)).is_err());
    assert!(e.set_param(ParamId::FilterCutoff, ParamValue::Number(1e6), s(0.0)).is_err());
    assert!(e.set_param(ParamId::FilterCutoff, ParamValue::Bool(true), s(0.0)).is_err());
}

#[test]
fn a_cutoff_sweep_does_not_zipper() {
    let p = PatchParams { filter_cutoff: 100.0, ..sine() };
    let (l, _) = run(1.5, p, |e| {
        e.note_on(69, 127, s(0.0));
        for i in 0..=200 {
            let hz = 100.0 * 80f64.powf(f64::from(i) / 200.0);
            e.set_param(ParamId::FilterCutoff, ParamValue::Number(hz), s(0.25 + f64::from(i) * 0.005))
                .unwrap();
        }
    });
    assert_eq!(find_clicks(&l, natural_step(440.0) * 1.4), Vec::<usize>::new());
    assert!(peak(&l[at(0.5)..]) > 0.1, "the filter opened up");
}

#[test]
fn mixer_and_pitch_changes_while_holding_a_note_are_click_free() {
    let (l, _) = run(1.2, sine(), |e| {
        e.note_on(69, 127, s(0.0));
        for i in 0..=100 {
            let f = f64::from(i);
            e.set_param(ParamId::MixOscA, ParamValue::Number(0.8 - 0.7 * f / 100.0), s(0.3 + f * 0.005))
                .unwrap();
        }
        for i in 0..=100 {
            let f = f64::from(i);
            e.set_param(ParamId::OscAFine, ParamValue::Number(-50.0 + f), s(0.8 + f * 0.002)).unwrap();
        }
    });
    assert_eq!(find_clicks(&l, natural_step(450.0)), Vec::<usize>::new());
}

// ── playing ────────────────────────────────────────────────────────────────────────────────

#[test]
fn a_default_patch_note_sounds_at_the_right_pitch_in_stereo() {
    let mut e = Engine::new(&patch(), SR);
    e.note_on(69, 100, s(0.0));
    let (l, r) = render_stereo(1.5, SR, &mut e);
    let f = dominant_frequency(&l, SR, 32_768, at(0.5), 100.0, 3000.0);
    assert!((f - 440.0).abs() / 440.0 < 0.01, "{f}");
    assert_eq!(l.len(), r.len());
}

#[test]
fn a_chord_sounds_all_its_notes() {
    let (l, _) = run(1.5, sine(), |e| {
        for n in [60, 64, 67] {
            e.note_on(n, 100, s(0.0));
        }
    });
    let window = &l[at(0.5)..at(0.5) + 32_768];
    for n in [60u8, 64, 67] {
        let hz = 440.0 * 2f64.powf((f64::from(n) - 69.0) / 12.0);
        let best =
            (-12..=12).map(|d| tone_amplitude(window, SR, hz + f64::from(d) * 0.25)).fold(0.0, f64::max);
        assert!(best > 0.05, "note {n}: {best}");
    }
}

#[test]
fn release_dies_away_and_the_voice_is_cleaned_up() {
    let p = PatchParams { amp_env_release: 0.2, ..patch() };
    let (l, mut e) = run(1.5, p, |e| {
        e.note_on(60, 100, s(0.0));
        e.note_off(60, s(0.5));
    });
    assert!(peak(&l[at(0.9)..]) < 1e-3);
    let mut l2 = [0.0; BLOCK];
    let mut r2 = [0.0; BLOCK];
    e.process_stereo(&mut l2, &mut r2, SampleTime(at(2.0) as u64));
    assert_eq!(e.voice_count(), 0);
}

#[test]
fn sustain_pedal_holds_a_released_note_until_lifted() {
    let p = PatchParams { amp_env_release: 0.05, ..sine() };
    let (l, _) = run(2.0, p, |e| {
        e.set_sustain(true, s(0.0));
        e.note_on(69, 100, s(0.0));
        e.note_off(69, s(0.3));
        e.set_sustain(false, s(1.0));
    });
    assert!(rms(&l[at(0.5)..at(0.9)]) > 0.05, "still sounding after key-up");
    assert!(peak(&l[at(1.3)..]) < 1e-3, "gone after pedal-up");
}

#[test]
fn mono_mode_plays_one_voice_and_lowering_the_voice_count_steals() {
    let mono_patch = PatchParams { voice_mode: VoiceMode::Mono, ..patch() };
    let (_, e) = run(0.5, mono_patch, |e| {
        for (i, n) in [60u8, 64, 67].into_iter().enumerate() {
            e.note_on(n, 100, s(i as f64 * 0.01));
        }
    });
    assert_eq!(e.voice_count(), 1);

    let (l, e) = run(0.5, patch(), |e| {
        for n in [60, 62, 64, 65, 67] {
            e.note_on(n, 100, s(0.0));
        }
        e.set_param(ParamId::VoiceCount, ParamValue::Number(2.0), s(0.1)).unwrap();
    });
    assert!(e.voice_count() <= 2);
    assert!(rms(&l[at(0.3)..at(0.5)]) > 0.01, "the two newest notes keep sounding");
}

#[test]
fn stealing_at_the_voice_limit_fades_instead_of_clicking() {
    let p = PatchParams { voice_count: 2.0, ..sine() };
    let (l, e) = run(1.0, p, |e| {
        e.note_on(57, 127, s(0.0));
        e.note_on(64, 127, s(0.0));
        e.note_on(69, 127, s(0.3)); // steals 57 with a 5 ms fade
    });
    assert_eq!(e.voice_count(), 2);
    // Two sines summed plus a third starting: allow the new note's attack but no hard step.
    assert_eq!(find_clicks(&l, 0.05), Vec::<usize>::new());
    let after = &l[at(0.4)..at(0.4) + 19_200];
    assert!(tone_amplitude(after, SR, 220.0) < 0.01, "the stolen note is gone");
    assert!(tone_amplitude(after, SR, 440.0) > 0.05, "the new note sounds");
}

#[test]
fn panic_silences_everything_fast() {
    let p = PatchParams { amp_env_release: 5.0, ..patch() };
    let (l, e) = run(1.0, p, |e| {
        e.note_on(60, 100, s(0.0));
        e.note_on(64, 100, s(0.0));
        e.all_notes_off(s(0.3));
    });
    assert!(rms(&l[at(0.2)..at(0.29)]) > 0.01);
    assert!(peak(&l[at(0.4)..]) < 1e-3);
    assert_eq!(e.voice_count(), 0);
}

#[test]
fn reports_voice_states_for_the_ui_while_playing() {
    let mut e = Engine::new(&patch(), SR);
    e.note_on(62, 90, s(0.0));
    let mut l = [0.0; 16];
    let mut r = [0.0; 16];
    e.process_stereo(&mut l, &mut r, SampleTime(0));
    let states = e.voice_states();
    assert_eq!(states.len(), 1);
    let st = states[0];
    assert_eq!((st.pitch, st.velocity, st.held), (62, 90, true));
    assert_eq!(st.amp.stage, EnvStage::Attack);
    let mut buf = [st; 4];
    assert_eq!(e.write_voice_states(&mut buf), 1);
    assert!((0.0..1.0).contains(&e.lfo_phase()));
}

#[test]
fn commands_apply_at_their_exact_frame_inside_a_block() {
    let (l, _) = run(0.1, sine(), |e| {
        e.note_on(69, 127, SampleTime(1000).to_seconds(SR));
    });
    assert!(peak(&l[..1000]) == 0.0, "nothing before the note");
    let first = first_above(&l, 0.0).unwrap();
    assert!((1000..1004).contains(&first), "{first}");
}

// ── voicing ────────────────────────────────────────────────────────────────────────────────

#[test]
fn legato_glides_without_retriggering_the_envelope() {
    let p = PatchParams {
        voice_mode: VoiceMode::Legato,
        voice_glide: 0.2,
        amp_env_attack: 0.05,
        amp_env_sustain: 0.5,
        amp_env_decay: 0.05,
        ..sine()
    };
    let (l, e) = run(1.2, p, |e| {
        e.note_on(57, 127, s(0.0)); // A3
        e.note_on(69, 127, s(0.5)); // A4, overlapping: legato
    });
    assert_eq!(e.voice_count(), 1);
    // Level does not re-attack: no window after 0.5 s is louder than sustain (0.5 of peak).
    let sustain_rms = rms(&l[at(0.3)..at(0.45)]);
    assert!(rms(&l[at(0.5)..at(0.56)]) < sustain_rms * 1.2, "no envelope retrigger");
    // Mid-glide pitch lies between the two notes; after the glide it is the new one.
    let mid = pitch_by_zero_crossings(&l[at(0.53)..at(0.57)], SR).unwrap();
    assert!(mid > 230.0 && mid < 420.0, "mid-glide {mid}");
    let end = pitch_by_zero_crossings(&l[at(0.9)..at(1.1)], SR).unwrap();
    assert!((end - 440.0).abs() < 2.0, "{end}");
}

#[test]
fn mono_retriggers_and_returns_to_the_held_note() {
    let p = PatchParams { voice_mode: VoiceMode::Mono, ..sine() };
    let (l, _) = run(1.0, p, |e| {
        e.note_on(57, 127, s(0.0));
        e.note_on(69, 127, s(0.3));
        e.note_off(69, s(0.6));
    });
    let a = pitch_by_zero_crossings(&l[at(0.1)..at(0.28)], SR).unwrap();
    let b = pitch_by_zero_crossings(&l[at(0.35)..at(0.58)], SR).unwrap();
    let c = pitch_by_zero_crossings(&l[at(0.65)..at(0.95)], SR).unwrap();
    assert!((a - 220.0).abs() < 1.0 && (b - 440.0).abs() < 1.0 && (c - 220.0).abs() < 1.0, "{a} {b} {c}");
}

// ── load_patch ─────────────────────────────────────────────────────────────────────────────

#[test]
fn load_patch_applies_what_changed_to_sounding_notes() {
    let (l, _) = run(1.5, sine(), |e| {
        e.note_on(69, 127, s(0.0));
        e.load_patch(&PatchParams { osc_a_octave: 1.0, ..sine() }, s(0.0));
    });
    let f = dominant_frequency(&l, SR, 16_384, at(1.0), 100.0, 3000.0);
    assert!((f - 880.0).abs() / 880.0 < 0.02, "{f}");
}

#[test]
fn switching_voicing_mode_with_notes_held_leaves_nothing_stuck() {
    let (l, mut e) = run(1.0, patch(), |e| {
        e.note_on(60, 100, s(0.0));
        e.note_on(64, 100, s(0.0));
        e.load_patch(&PatchParams { voice_mode: VoiceMode::Mono, ..patch() }, s(0.2));
    });
    assert!(e.voice_states().iter().all(|v| !v.held));
    assert!(peak(&l[at(0.3)..]) < 1e-3, "nothing left sounding");
    e.note_on(67, 100, s(1.0));
    let mut b = [0.0; BLOCK];
    let mut b2 = [0.0; BLOCK];
    e.process_stereo(&mut b, &mut b2, SampleTime(at(1.0) as u64));
    assert_eq!(e.voice_count(), 1);
    assert_eq!(e.take_retired().count(), 1, "the loaded patch comes back for dropping");
}

#[test]
fn load_patch_of_the_same_patch_changes_nothing() {
    let notes = [NoteEvent::new(60, 0.0, 0.4)];
    let (a, _) = render_patch(&patch(), &notes, 0.5, SR, None);
    let (b, _) = run(0.5, patch(), |e| {
        e.note_on(60, 100, s(0.0));
        e.note_off(60, s(0.4));
        e.load_patch(&patch(), s(0.1));
    });
    assert_eq!(a, b);
}

// ── offline render ─────────────────────────────────────────────────────────────────────────

/// Ports `start-time.audio.test.ts`: a note scheduled ahead sounds exactly like the same note at
/// time 0, only later.
#[test]
fn a_future_note_is_the_t0_note_shifted() {
    for wave in [Waveform::Pulse, Waveform::Sawtooth, Waveform::Square, Waveform::Sine] {
        let p = PatchParams {
            osc_a_waveform: wave,
            mix_osc_a: 1.0,
            filter_cutoff: 1500.0,
            filter_resonance: 6.0,
            amp_env_attack: 0.002,
            amp_env_velocity: 0.0,
            ..PatchParams::default()
        };
        let note = |start| [NoteEvent { pitch: 57, start, duration: 0.15, velocity: 110 }];
        let (l0, r0) = render_patch(&p, &note(0.0), 0.6, SR, None);
        let (l1, r1) = render_patch(&p, &note(0.2), 0.6, SR, None);
        let (now, later) = (mono(&l0, &r0), mono(&l1, &r1));
        let shift = at(0.2);
        assert!(peak(&later[..shift]) < 1e-7, "{wave:?}: silent before the note");
        let worst = (0..now.len() - shift).map(|i| (now[i] - later[i + shift]).abs()).fold(0.0f32, f32::max);
        assert!(worst < 1e-4, "{wave:?}: {worst}");
    }
}

#[test]
#[ignore = "needs the R2.5 effects chain"]
fn delay_echoes_and_reverb_tails_after_the_note_ends() {
    let dry_p = PatchParams { amp_env_release: 0.01, amp_env_decay: 0.01, ..patch() };
    let wet_p = PatchParams {
        delay_on: true,
        delay_time: 0.5,
        delay_mix: 0.8,
        reverb_on: true,
        reverb_mix: 0.6,
        ..dry_p
    };
    let notes = [NoteEvent { pitch: 60, start: 0.0, duration: 0.1, velocity: 127 }];
    let (dry, _) = render_patch(&dry_p, &notes, 2.0, SR, None);
    let (wet, _) = render_patch(&wet_p, &notes, 2.0, SR, None);
    assert!(peak(&dry[at(0.6)..at(0.7)]) < 1e-3);
    assert!(rms(&wet[at(0.6)..at(0.7)]) > 0.005, "echo at 0.5 s");
    assert!(rms(&wet[at(1.6)..at(1.8)]) > 0.0005, "reverb tail");
}

#[test]
fn lfo_to_pitch_spreads_the_spectral_line() {
    let p = PatchParams { master_tune: 440.0, ..sine() };
    let (vib, _) = run(1.2, p, |e| {
        e.set_param(ParamId::LfoDepth, ParamValue::Number(0.5), s(0.0)).unwrap();
        e.set_param(ParamId::LfoRate, ParamValue::Number(5.0), s(0.0)).unwrap();
        e.set_param(ParamId::LfoDestination, ParamValue::Enum("pitch"), s(0.0)).unwrap();
        e.note_on(69, 127, s(0.0));
    });
    let (steady, _) = run(1.2, p, |e| e.note_on(69, 127, s(0.0)));
    let amp = |x: &[f32]| tone_amplitude(&x[at(0.5)..at(0.5) + 9600], SR, 440.0);
    assert!(amp(&vib) < amp(&steady) * 0.8);
}

#[test]
fn tempo_changes_retune_the_synced_lfo() {
    let p = PatchParams { lfo_sync: true, lfo_division: Division::Quarter, ..patch() };
    let mut e = Engine::new(&p, SR);
    assert!((lfo_rate_hz(&p, 120.0) - 2.0).abs() < 1e-12);
    e.set_tempo(60.0, s(0.0));
    let (_l, _r) = render_stereo(0.5, SR, &mut e);
    assert!((e.lfo_phase() - 0.5).abs() < 0.01, "1 Hz LFO is half a cycle in at 0.5 s: {}", e.lfo_phase());
}
