//! Real-time safety for the audio-side sequencer, the metronome and the mixer (plan R2.8): queueing,
//! dispatching, silencing and mixing never allocate or free. (`SequencerFeed`, which advances the
//! plan, runs on the control side and may allocate.)

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use synth_core::contracts::{MAX_TRACKS, SampleTime};
use synth_dsp::metronome::Metronome;
use synth_dsp::mixer::{Mixer, TrackSource};
use synth_dsp::process::BLOCK;
use synth_dsp::sequencer::{NoteSink, SeqEvent, SeqEventKind, Sequencer};

#[global_allocator]
static ALLOC: AllocDisabler = AllocDisabler;

struct Count(usize);
impl NoteSink for Count {
    fn note_on(&mut self, _: usize, _: u8, _: u8, _: SampleTime) {
        self.0 += 1;
    }
    fn note_off(&mut self, _: usize, _: u8, _: SampleTime) {
        self.0 += 1;
    }
    fn all_notes_off(&mut self, _: usize, _: SampleTime) {}
}

struct Dc;
impl TrackSource for Dc {
    fn render(&mut self, track: usize, left: &mut [f32], right: &mut [f32], _: SampleTime) {
        left.fill(0.1 * track as f32);
        right.fill(0.1);
    }
}

#[test]
fn sequencer_metronome_and_mixer_process_without_allocating() {
    let mut seq = Sequencer::new(48_000.0);
    let mut met = Metronome::new(48_000.0);
    let mut mixer = Mixer::new(48_000.0, BLOCK);
    let mut sink = Count(0);
    let (mut l, mut r) = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
    assert_no_alloc(|| {
        for t in 0..MAX_TRACKS {
            mixer.add_track(t);
            mixer.set_send(t, 0.3);
        }
        for b in 0..2000u64 {
            let start = b * BLOCK as u64;
            for k in 0..4u64 {
                let frame = SampleTime(start + 200 + k * 37);
                let track = (k % 8) as u8;
                let pitch = (b % 100) as u8 + k as u8;
                seq.push(SeqEvent { frame, kind: SeqEventKind::NoteOn { track, pitch, velocity: 100 } });
                seq.push(SeqEvent {
                    frame: SampleTime(frame.0 + 500),
                    kind: SeqEventKind::NoteOff { track, pitch },
                });
            }
            if b % 10 == 0 {
                seq.push(SeqEvent {
                    frame: SampleTime(start + 50),
                    kind: SeqEventKind::Click { accent: b % 40 == 0 },
                });
                met.trigger(SampleTime(start + 3), b % 20 == 0);
            }
            if b % 333 == 0 {
                seq.silence(SampleTime(start), &mut sink);
                mixer.set_solo((b % 8) as usize, b % 666 == 0);
                mixer.set_mute(3, b % 999 == 0);
                mixer.set_volume_db(2, -6.0);
            }
            seq.process(SampleTime(start), &mut l, &mut r, &mut sink);
            met.process(&mut l, &mut r, SampleTime(start));
            mixer.process(&mut l, &mut r, SampleTime(start), &mut Dc);
            let _ = mixer.send(1);
        }
    });
    assert!(sink.0 > 1000);
    assert_eq!(seq.dropped(), 0);
}
