//! Real-time safety (plan 6.3) for the engine: applying commands and rendering never allocates or
//! frees. Patches for `LoadPatch` are boxed before, and dropped after, the checked region.

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use synth_core::contracts::{
    CommandKind, EngineCommand, EnvPosition, EnvStage, SampleTime, Seconds, TrackSlot, VoiceState,
};
use synth_core::params::{
    FilterType, LfoDestination, ParamId, ParamValue, PatchParams, SubWaveform, VoiceMode, WaveformOrOff,
};
use synth_dsp::engine::Engine;
use synth_dsp::process::{BLOCK, ProcessStereo};

#[global_allocator]
static ALLOC: AllocDisabler = AllocDisabler;

const SR: f64 = 48_000.0;

fn frame(t: f64) -> SampleTime {
    Seconds(t).to_samples(SR)
}

#[test]
fn engine_processes_commands_and_renders_without_allocating() {
    let rich = PatchParams {
        osc_b_waveform: WaveformOrOff::Pulse,
        mix_osc_b: 0.5,
        sub_waveform: SubWaveform::Square,
        mix_sub: 0.3,
        mix_noise: 0.1,
        filter_type: FilterType::Bandpass,
        filter_env_amount: 0.5,
        lfo_depth: 0.5,
        lfo_destination: LfoDestination::Cutoff,
        lfo_retrigger: true,
        dist_on: true,
        delay_on: true,
        reverb_on: true,
        ..PatchParams::default()
    };
    let mono = Box::new(PatchParams { voice_mode: VoiceMode::Legato, voice_glide: 0.1, ..rich });
    let back = Box::new(PatchParams::default());

    // Reverb starts on: attaching a convolver allocates (R2.5's ReverbHub builds it on attach), so
    // the hub must already run the size the commands switch to.
    let mut engine = Engine::new(&PatchParams { reverb_on: true, ..PatchParams::default() }, SR);
    let mut left = vec![0.0f32; BLOCK];
    let mut right = vec![0.0f32; BLOCK];
    let track = TrackSlot(0);
    let pos = EnvPosition { stage: EnvStage::Attack, elapsed: 0.0, level: 0.0 };
    let blank =
        VoiceState { id: 0, pitch: 0, velocity: 0, held: false, amp: pos, filter: pos, lfo_phase: 0.0 };
    let mut states = [blank; 8];

    assert_no_alloc(|| {
        let cmd = |t: f64, kind| EngineCommand { at: frame(t), kind };
        // A chord beyond the voice limit (stealing), a param sweep, sustain, a patch load that
        // changes mode while notes are held, legato notes, panic, and a load back.
        for (i, pitch) in (48u8..60).enumerate() {
            engine.schedule(cmd(0.01 * i as f64, CommandKind::NoteOn { track, pitch, velocity: 100 }));
        }
        for i in 0..50 {
            let value = ParamValue::Number(200.0 + 100.0 * f64::from(i));
            engine.schedule(cmd(
                0.2 + 0.003 * f64::from(i),
                CommandKind::SetParam { track, id: ParamId::FilterCutoff, value },
            ));
        }
        engine.schedule(cmd(0.3, CommandKind::Sustain { track, down: true }));
        for pitch in 48u8..52 {
            engine.schedule(cmd(0.35, CommandKind::NoteOff { track, pitch }));
        }
        engine.schedule(cmd(0.4, CommandKind::Sustain { track, down: false }));
        engine.schedule(cmd(0.5, CommandKind::SetTempo { bpm: 90.0 }));
        engine.schedule(cmd(0.5, CommandKind::SetTrackGain { track, gain: 0.5 }));
        engine.schedule(cmd(0.6, CommandKind::LoadPatch { track, params: mono }));
        for (i, pitch) in [60u8, 64, 67, 72].into_iter().enumerate() {
            engine.schedule(cmd(0.7 + 0.05 * i as f64, CommandKind::NoteOn { track, pitch, velocity: 90 }));
        }
        engine.schedule(cmd(1.0, CommandKind::AllNotesOff { track: None }));
        engine.schedule(cmd(1.1, CommandKind::LoadPatch { track, params: back }));
        engine.schedule(cmd(1.2, CommandKind::NoteOn { track, pitch: 69, velocity: 127 }));
        engine.schedule(cmd(1.4, CommandKind::NoteOff { track, pitch: 69 }));

        for b in 0..(2.0 * SR) as u64 / BLOCK as u64 {
            engine.process_stereo(&mut left, &mut right, SampleTime(b * BLOCK as u64));
            let _ = engine.write_voice_states(&mut states);
            let _ = engine.lfo_phase();
        }
    });
    assert!(left.iter().all(|v| v.is_finite()));
    assert_eq!(engine.take_retired().count(), 2);
}
