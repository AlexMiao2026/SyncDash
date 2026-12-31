// Presets edit Job::exclude directly. Derive checkbox state from that list using engine-supplied patterns.

import type { JunkPresetDto } from '#core/types/generated/JunkPresetDto.ts';

/// Match job::junk::same_exclude_entry for line identity. NFC reconciles decomposed paths,
/// and uppercase handles folds such as ß to SS. Rust alone interprets glob semantics.
function foldExcludeEntry(s: string): string {
  return s.trim().normalize('NFC').toUpperCase().replace(/\\/g, '/');
}

function sameExcludeEntry(a: string, b: string): boolean {
  return foldExcludeEntry(a) === foldExcludeEntry(b);
}

export function excludeLines(text: string): string[] {
  return text.split('\n').map((l) => l.trim()).filter(Boolean);
}

/// Hand edits can leave only part of a preset present.
export function presetState(p: JunkPresetDto, lines: string[]): { present: number; state: 'on' | 'off' | 'some' } {
  const have = new Set(lines.map(foldExcludeEntry));
  const present = p.patterns.filter((x) => have.has(foldExcludeEntry(x))).length;
  return { present, state: present === p.patterns.length ? 'on' : present === 0 ? 'off' : 'some' };
}

/// Removing a preset relies on disjoint pattern sets, enforced by Rust tests.
export function togglePreset(p: JunkPresetDto, text: string, on: boolean): string {
  const lines = excludeLines(text);
  if (on) {
    const have = new Set(lines.map(foldExcludeEntry));
    return [...lines, ...p.patterns.filter((x) => !have.has(foldExcludeEntry(x)))].join('\n');
  }
  const drop = new Set(p.patterns.map(foldExcludeEntry));
  return lines.filter((l) => !drop.has(foldExcludeEntry(l))).join('\n');
}

/// Use engine line identity so manual additions also update preset state.
export function addExcludeEntries(existing: string[], add: string[]): { next: string[]; added: string[] } {
  const next = [...existing];
  const added: string[] = [];
  for (const m of add) {
    if (next.some((e) => sameExcludeEntry(e, m))) continue;
    next.push(m);
    added.push(m);
  }
  return { next, added };
}

export interface PresetSummary {
  on: string[];
  partial: { label: string; present: number; total: number }[];
  /// Lines that belong to no preset
  custom: number;
}

export function summarizePresets(exclude: string[], presets: JunkPresetDto[]): PresetSummary {
  const on: string[] = [];
  const partial: { label: string; present: number; total: number }[] = [];
  const claimed = new Set<string>();
  for (const p of presets) {
    const { present, state } = presetState(p, exclude);
    if (state === 'on') on.push(p.label);
    else if (state === 'some') partial.push({ label: p.label, present, total: p.patterns.length });
    for (const pat of p.patterns) claimed.add(foldExcludeEntry(pat));
  }
  const custom = exclude.filter((e) => !claimed.has(foldExcludeEntry(e))).length;
  return { on, partial, custom };
}
