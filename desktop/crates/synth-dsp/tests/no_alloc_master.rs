//! Real-time safety for the master chain (plan R2.6): processing, volume changes and meter reads
//! never touch the heap. The `Analyser` runs on the UI thread but also allocates only in `new`.

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use synth_core::contracts::{AnalyserLike, SampleTime};
use synth_dsp::analysis::Analyser;
use synth_dsp::master::MasterChain;
use synth_dsp::process::{BLOCK, ProcessStereo};

#[global_allocator]
static ALLOC: AllocDisabler = AllocDisabler;

#[test]
fn master_chain_processes_without_allocating() {
    let mut chain = MasterChain::new(48000.0, -12.0);
    let mut l = [0.0f32; BLOCK];
    let mut r = [0.0f32; BLOCK];
    assert_no_alloc(|| {
        for b in 0..400u32 {
            for (i, (a, c)) in l.iter_mut().zip(r.iter_mut()).enumerate() {
                let t = f64::from(b) * BLOCK as f64 + i as f64;
                *a = (4.0 * (t * 0.05).sin()) as f32;
                *c = -*a;
            }
            if b % 50 == 0 {
                chain.set_volume_db(f64::from(b % 100) * -0.3);
            }
            chain.process_stereo(&mut l, &mut r, SampleTime(u64::from(b) * BLOCK as u64));
            let m = chain.read_meter();
            if b % 7 == 0 {
                chain.reset_clip();
            }
            assert!(m.peak.is_finite());
        }
    });
}

#[test]
fn analyser_reads_without_allocating() {
    let mut a = Analyser::default();
    let block: [f32; BLOCK] = std::array::from_fn(|i| (i as f32 * 0.1).sin());
    let mut db = [0.0f32; 1024];
    let mut bytes = [0u8; 1024];
    let mut time = [0.0f32; 2048];
    assert_no_alloc(|| {
        for _ in 0..20 {
            a.push(&block);
            a.float_frequency_data(&mut db);
            a.get_byte_frequency_data(&mut bytes);
            a.float_time_domain_data(&mut time);
        }
    });
}
