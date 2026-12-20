/**
 * Writes the JSON fixtures the Rust port is checked against (plan R0.2 and R0.3). Run from the
 * repository root after a change to the TypeScript registry or project format, then commit the result:
 *
 *   npx tsx desktop/scripts/dump-ts-fixtures.ts
 *
 * - ts-registry.json: every parameter definition and section, exactly as the TS registry has them.
 * - js-project.synthlab.json: a project saved by the JS app's own serialiser, with two tracks,
 *   notes and a factory preset, so the Rust contracts must load what a real save contains.
 */
import { writeFileSync } from 'node:fs';
import { PARAM_DEFS, SECTIONS } from '../../src/core/params/registry';
import { createProject, createTrack } from '../../src/core/contracts/project';
import { createPatch, parsePreset } from '../../src/core/contracts/patch';
import { serialiseProject } from '../../src/core/project-file';
import factoryPresets from '../../src/presets/factory-presets.json';

const out = 'desktop/crates/synth-core/tests/fixtures';

writeFileSync(`${out}/ts-registry.json`, `${JSON.stringify({ params: PARAM_DEFS, sections: SECTIONS }, null, 2)}\n`);

const project = createProject();
project.name = 'Fixture song';
project.tempo = 96;
project.timeSignature = { numerator: 3, denominator: 4 };
project.lengthBars = 4;
project.loop = { enabled: false, startBar: 1, endBar: 3 };
project.tracks[0]!.notes = [
  { id: 'n_1', pitch: 60, start: 0, duration: 480, velocity: 100 },
  { id: 'n_2', pitch: 64, start: 480, duration: 240, velocity: 80 },
];
const preset = parsePreset(factoryPresets[1]);
if (!preset.ok) throw new Error(preset.error);
const bass = createTrack(1, preset.value.patch);
bass.name = 'Bass';
bass.volumeDb = -6.5;
bass.mute = true;
bass.notes = [{ id: 'n_3', pitch: 36, start: 2880, duration: 1440, velocity: 127 }];
project.tracks.push(bass);
project.tracks[0]!.patch = createPatch('Edited', { 'filter-cutoff': 1234.5, 'osc-b-waveform': 'pulse', 'lfo-sync': true });

writeFileSync(`${out}/js-project.synthlab.json`, `${serialiseProject(project, new Date('2026-12-20T12:00:00Z'))}\n`);
