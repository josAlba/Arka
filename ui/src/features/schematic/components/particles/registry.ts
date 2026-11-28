/**
 * Paths of the lines that can carry particles. Each line edge registers its
 * SVG path; the single canvas layer samples it (`getPointAtLength`) into a
 * lookup table and draws every particle in one pass.
 */
import { createSim, type TrackSim } from './simulation';

export interface FlowTrack {
  id: string;
  el: SVGPathElement | null;
  d: string;
  /** Sampled points [x0, y0, x1, y1, …] in flow coordinates. */
  lut: Float32Array;
  lutD: string;
  length: number;
  planIds: string[];
  serverId: string;
  sizeBytes: number;
  /** The line is copying (or restoring). */
  active: boolean;
  /** Identity colour of the line (`vivid` and its `glow`). */
  color: TrackColor;
  /** Restoring: the particles travel from the Mac back to the server. */
  reverse: boolean;
  /** A line Mac → destination: paced by `destination://progress`. */
  destinationId?: string;
  /** Servers whose tasks use that destination (hover dimming). */
  serverIds?: string[];
  /** Particle density factor (1 = "Normal"). */
  density?: number;
  /** Mac → an encrypting destination: past the ring near the Mac particles are sealed capsules. */
  sealed?: boolean;
  sim: TrackSim;
}

export interface TrackColor {
  core: string;
  glow: string;
}

const tracks = new Map<string, FlowTrack>();

export interface TrackInput {
  el: SVGPathElement | null;
  d: string;
  planIds: string[];
  serverId: string;
  sizeBytes: number;
  active: boolean;
  color: TrackColor;
  reverse: boolean;
  destinationId?: string;
  serverIds?: string[];
  density?: number;
  sealed?: boolean;
}

export function upsertTrack(id: string, input: TrackInput): void {
  const existing = tracks.get(id);
  if (existing) {
    Object.assign(existing, input);
    return;
  }
  if (!input.active) return;
  tracks.set(id, { id, ...input, lut: new Float32Array(0), lutD: '', length: 0, sim: createSim() });
}

export function removeTrack(id: string): void {
  tracks.delete(id);
}

export function allTracks(): IterableIterator<FlowTrack> {
  return tracks.values();
}

const SAMPLE_PX = 6;

/** Re-samples the path when its geometry changed (drag, tween, re-layout). */
export function refreshLut(track: FlowTrack): void {
  if (!track.el || track.lutD === track.d) return;
  const el = track.el;
  const length = el.getTotalLength();
  const n = Math.max(16, Math.ceil(length / SAMPLE_PX));
  const lut = new Float32Array(n * 2);
  for (let i = 0; i < n; i++) {
    const pt = el.getPointAtLength((length * i) / (n - 1));
    lut[i * 2] = pt.x;
    lut[i * 2 + 1] = pt.y;
  }
  track.lut = lut;
  track.length = length;
  track.lutD = track.d;
}

/** Point and unit normal at t ∈ [0, 1] (linear interpolation in the LUT). */
export function sample(track: FlowTrack, t: number, out: { x: number; y: number; nx: number; ny: number }): void {
  const n = track.lut.length / 2;
  const f = Math.min(Math.max(t, 0), 1) * (n - 1);
  const i = Math.min(n - 2, Math.floor(f));
  const k = f - i;
  const x0 = track.lut[i * 2] ?? 0;
  const y0 = track.lut[i * 2 + 1] ?? 0;
  const x1 = track.lut[i * 2 + 2] ?? x0;
  const y1 = track.lut[i * 2 + 3] ?? y0;
  out.x = x0 + (x1 - x0) * k;
  out.y = y0 + (y1 - y0) * k;
  const dx = x1 - x0;
  const dy = y1 - y0;
  const len = Math.hypot(dx, dy) || 1;
  out.nx = -dy / len;
  out.ny = dx / len;
}
