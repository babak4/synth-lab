//! `cargo xtask render-presets` (plan milestone M1): renders every factory preset and every "Try
//! this" patch from `content/help/` to a WAV file, so the sound can be A/B'd against the JS app.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use synth_content::{HelpContent, TryValue};
use synth_core::contracts::Preset;
use synth_core::contracts::patch::value_from_json;
use synth_core::params::{ParamId, PatchParams};
use synth_dsp::engine::{NoteEvent, render_patch};

const SAMPLE_RATE: f64 = 48000.0;
const SECONDS: f64 = 4.0;
const DEFAULT_PITCH: u8 = 60;

/// Renders into `out_dir`; returns the number of files written.
pub fn render_presets(repo: &Path, out_dir: &Path) -> Result<usize, String> {
    fs::create_dir_all(out_dir).map_err(|e| format!("could not create {}: {e}", out_dir.display()))?;
    let presets_path = repo.join("src/presets/factory-presets.json");
    let json = fs::read_to_string(&presets_path).map_err(|e| format!("{}: {e}", presets_path.display()))?;
    let presets: Vec<Preset> = serde_json::from_str(&json).map_err(|e| format!("factory presets: {e}"))?;
    let mut written = 0;
    for preset in &presets {
        let pitch = preset.audition_pitch.unwrap_or(DEFAULT_PITCH);
        write_render(&out_dir.join(format!("preset-{}.wav", preset.id)), &preset.patch.params, pitch)?;
        written += 1;
    }

    let help = HelpContent::load(&repo.join("content/help")).map_err(|e| format!("help content: {e}"))?;
    for entry in &help.entries {
        for (i, t) in entry.front.try_this.iter().enumerate() {
            let mut params = PatchParams::default();
            for (id, value) in &t.patch {
                let Some(pid) = ParamId::from_id(id) else { continue };
                let json = match value {
                    TryValue::Number(n) => serde_json::json!(n),
                    TryValue::Text(s) => serde_json::json!(s),
                    TryValue::Bool(b) => serde_json::json!(b),
                };
                if let Ok(v) = value_from_json(pid, &json) {
                    // Global parameters (master volume, tempo) are not part of a patch.
                    let _ = params.set(pid, v);
                }
            }
            let name = format!("try-{}-{}.wav", entry.front.id, i + 1);
            write_render(&out_dir.join(name), &params, t.note.unwrap_or(DEFAULT_PITCH))?;
            written += 1;
        }
    }
    Ok(written)
}

/// A held note, then a short phrase, so attack, sustain, release and glide are all heard.
fn write_render(path: &Path, params: &PatchParams, pitch: u8) -> Result<(), String> {
    let notes = [
        NoteEvent::new(pitch, 0.0, 1.5),
        NoteEvent::new(pitch, 2.0, 0.25),
        NoteEvent::new(pitch.saturating_add(7), 2.25, 0.25),
        NoteEvent::new(pitch.saturating_add(12), 2.5, 0.5),
    ];
    let (left, right) = render_patch(params, &notes, SECONDS, SAMPLE_RATE, None);
    write_wav(path, &left, &right).map_err(|e| format!("{}: {e}", path.display()))
}

/// 32-bit float stereo WAV.
fn write_wav(path: &Path, left: &[f32], right: &[f32]) -> io::Result<()> {
    let frames = left.len().min(right.len());
    let data_len = (frames * 2 * 4) as u32;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&(SAMPLE_RATE as u32).to_le_bytes());
    bytes.extend_from_slice(&(SAMPLE_RATE as u32 * 8).to_le_bytes());
    bytes.extend_from_slice(&8u16.to_le_bytes());
    bytes.extend_from_slice(&32u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for (l, r) in left.iter().zip(right).take(frames) {
        bytes.extend_from_slice(&l.to_le_bytes());
        bytes.extend_from_slice(&r.to_le_bytes());
    }
    fs::File::create(path)?.write_all(&bytes)
}
