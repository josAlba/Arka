/**
 * Moves the nodes toward their layout positions with `spring.soft`
 * (SDD §14.3 "Animación de apertura"): new children emerge from their parent,
 * staggered 40 ms; closing children travel back into it; "Restablecer" glides
 * everything home, staggered (SDD §14.3 "Disposición personal"). Only the nodes' `transform` changes (React Flow positions).
 */
import { useEffect, useRef, useState } from 'react';
import { subscribeFrame } from '@/design-system/frameLoop';
import { spring, stagger } from '@/design-system/motion';
import type { Positions, XY } from '../model/layout';

interface Body {
  x: number;
  y: number;
  vx: number;
  vy: number;
  delayMs: number;
}

export interface TweenTarget {
  positions: Positions;
  /** Where a node without a previous position starts (its parent). */
  originOf: (nodeId: string) => string | undefined;
  /** Stagger index of new children. */
  orderOf: (nodeId: string) => number;
  /** A change replays the glide of every node, staggered ("Restablecer" and its undo). */
  epoch?: number;
}

/** "Restablecer": the n-th node waits n × stagger, up to this many steps. */
const MAX_RESET_STEPS = 12;

const EPS = 0.25;

/** What the last spring run used, to know whether a new target needs one. */
export interface TweenRun {
  positions: Positions;
  epoch?: number;
  kick: number;
  reduced: boolean;
}

/** Same nodes at the same coordinates (a new map with the same values is a no-op). */
export function samePositions(a: Positions, b: Positions): boolean {
  if (a.size !== b.size) return false;
  for (const [id, point] of a) {
    const other = b.get(id);
    if (!other || point.x !== other.x || point.y !== other.y) return false;
  }
  return true;
}

/**
 * A new target restarts the spring only when the positions really changed (or the reduced
 * motion / "Restablecer" run changed). A live read model update that produces the same
 * positions (a probe, a volume's free space) does not restart the tween nor resubscribe the rAF.
 */
export function shouldRestartTween(prev: TweenRun | null, next: TweenRun | null): boolean {
  if (!next) return prev !== null;
  if (!prev) return true;
  return (
    prev.kick !== next.kick ||
    prev.reduced !== next.reduced ||
    prev.epoch !== next.epoch ||
    !samePositions(prev.positions, next.positions)
  );
}

export function stepSpring(body: Body, target: XY, dtS: number): boolean {
  const { stiffness, damping } = spring.soft;
  const ax = -stiffness * (body.x - target.x) - damping * body.vx;
  const ay = -stiffness * (body.y - target.y) - damping * body.vy;
  body.vx += ax * dtS;
  body.vy += ay * dtS;
  body.x += body.vx * dtS;
  body.y += body.vy * dtS;
  const settled =
    Math.abs(body.x - target.x) < EPS &&
    Math.abs(body.y - target.y) < EPS &&
    Math.abs(body.vx) < EPS &&
    Math.abs(body.vy) < EPS;
  if (settled) {
    body.x = target.x;
    body.y = target.y;
    body.vx = 0;
    body.vy = 0;
  }
  return settled;
}

export function useTweenedPositions(target: TweenTarget | null, reducedMotion: boolean) {
  const bodies = useRef(new Map<string, Body>());
  const [positions, setPositions] = useState<Positions>(() => new Map());
  const targetRef = useRef(target);
  // Bumped by `release()`: replays the spring toward the same target (a drag let go).
  const [kick, setKick] = useState(0);
  // Nodes under the pointer (dragged): the spring leaves them alone until `release()`.
  const held = useRef(new Set<string>());
  const epochRef = useRef(target?.epoch);
  const runRef = useRef<TweenRun | null>(null);
  // The running frame subscription. It survives a new target with the same positions (a live
  // read model update mid-glide must not leave the nodes half way) and is only dropped when the
  // spring really restarts, settles or the component unmounts.
  const frameRef = useRef<(() => void) | null>(null);

  useEffect(
    () => () => {
      frameRef.current?.();
      frameRef.current = null;
      // A remount (StrictMode) must restart the spring, not keep the stale run.
      runRef.current = null;
    },
    [],
  );

  useEffect(() => {
    targetRef.current = target;
    const run: TweenRun | null = target
      ? { positions: target.positions, ...(target.epoch !== undefined ? { epoch: target.epoch } : {}), kick, reduced: reducedMotion }
      : null;
    // A target with the same positions (a live update, not a layout change): keep the current
    // spring and do not resubscribe the frame loop.
    if (!shouldRestartTween(runRef.current, run)) return;
    runRef.current = run;
    frameRef.current?.();
    frameRef.current = null;
    if (!target) return;
    const map = bodies.current;
    // Forget nodes that left the graph.
    for (const id of [...map.keys()]) if (!target.positions.has(id)) map.delete(id);

    const firstLayout = map.size === 0;
    // A new epoch: every node already on screen glides home, one after the other.
    const restagger = !firstLayout && target.epoch !== epochRef.current;
    epochRef.current = target.epoch;
    if (restagger && !reducedMotion) {
      held.current.clear();
      let i = 0;
      for (const id of target.positions.keys()) {
        const body = map.get(id);
        if (body) body.delayMs = Math.min(i++, MAX_RESET_STEPS) * stagger.nodes * 1000;
      }
    }
    for (const [id, to] of target.positions) {
      if (map.has(id)) continue;
      const originId = target.originOf(id);
      const origin = originId ? (map.get(originId) ?? target.positions.get(originId)) : undefined;
      const start = !firstLayout && !reducedMotion && origin ? origin : to;
      map.set(id, {
        x: start.x,
        y: start.y,
        vx: 0,
        vy: 0,
        delayMs: firstLayout ? 0 : target.orderOf(id) * stagger.nodes * 1000,
      });
    }

    const snapshot = () => {
      const out: Positions = new Map();
      for (const [id, b] of map) out.set(id, { x: b.x, y: b.y });
      return out;
    };

    if (reducedMotion || firstLayout) {
      for (const [id, to] of target.positions) {
        const b = map.get(id);
        if (b && (!held.current.has(id) || restagger)) Object.assign(b, { x: to.x, y: to.y, vx: 0, vy: 0, delayMs: 0 });
      }
      setPositions(snapshot());
      return;
    }

    setPositions(snapshot());
    const stop = () => {
      unsubscribe();
      if (frameRef.current === stop) frameRef.current = null;
    };
    const unsubscribe = subscribeFrame((dtMs) => {
      const current = targetRef.current;
      if (!current) return;
      let allSettled = true;
      // Fixed sub-steps keep the spring stable at low frame rates.
      const steps = Math.max(1, Math.ceil(dtMs / 8));
      const dtS = dtMs / 1000 / steps;
      for (const [id, body] of map) {
        const to = current.positions.get(id);
        if (!to || held.current.has(id)) continue;
        if (body.delayMs > 0) {
          body.delayMs -= dtMs;
          allSettled = false;
          continue;
        }
        let settled = false;
        for (let i = 0; i < steps; i++) settled = stepSpring(body, to, dtS);
        if (!settled) allSettled = false;
      }
      setPositions(snapshot());
      if (allSettled) stop();
    });
    frameRef.current = stop;
  }, [target, reducedMotion, kick]);

  /** Dragging bypasses the spring (and holds the node until `release()`). */
  const setImmediate = (id: string, xy: XY) => {
    held.current.add(id);
    const body = bodies.current.get(id);
    if (body) Object.assign(body, { x: xy.x, y: xy.y, vx: 0, vy: 0, delayMs: 0 });
    setPositions((prev) => new Map(prev).set(id, xy));
  };

  /** Springs every node back to its target (e.g. a dragged server that stays in its group). */
  const release = () => {
    held.current.clear();
    setKick((k) => k + 1);
  };

  return { positions, setImmediate, release };
}
