import { useEffect, useRef } from 'react';
import {
  activeElapsedMs,
  calculateWindowRate,
  progressClockRunning,
} from '#core/application/progress/runstate.ts';
import type { RunState } from '#core/application/progress/runstate.ts';
import { observeGraphClock } from './graphClock.ts';

type GraphMetric = 'bytesDone' | 'itemsDone';

interface GraphProps {
  caption: string;
  metric: GraphMetric;
  runState: RunState;
  rateText: (state: RunState) => string;
}

function drawGraph(
  canvas: HTMLCanvasElement,
  state: RunState,
  metric: GraphMetric,
  total: number,
) {
  const context = canvas.getContext('2d');
  if (!context) return;
  const pixelRatio = window.devicePixelRatio || 1;
  const width = canvas.clientWidth;
  const height = canvas.clientHeight;
  const pixelWidth = Math.round(width * pixelRatio);
  const pixelHeight = Math.round(height * pixelRatio);
  if (canvas.width !== pixelWidth || canvas.height !== pixelHeight) {
    canvas.width = pixelWidth;
    canvas.height = pixelHeight;
  }
  context.setTransform(pixelRatio, 0, 0, pixelRatio, 0, 0);
  context.clearRect(0, 0, width, height);

  const style = getComputedStyle(canvas);
  const accentColor = style.getPropertyValue('--graph-color').trim()
    || style.getPropertyValue('--accent').trim();
  const mutedColor = style.getPropertyValue('--text-2').trim();
  const borderColor = style.getPropertyValue('--border').trim();

  const activeTimeMs = activeElapsedMs(state);
  const latestValue = state.samples.length ? state.samples[state.samples.length - 1][metric] : 0;
  const rate = calculateWindowRate(state, 60_000);
  const unitsPerSecond = metric === 'bytesDone'
    ? rate?.bytesPerSecond ?? 0
    : rate?.itemsPerSecond ?? 0;
  const remaining = Math.max(0, total - latestValue);
  const estimatedRemainingMs = !state.summary && unitsPerSecond > 1e-6 && total > 0
    ? remaining / unitsPerSecond * 1000
    : 0;
  const maximumTimeMs = Math.max(activeTimeMs + estimatedRemainingMs, activeTimeMs, 1000);
  const maximumValue = Math.max(total, latestValue, 1);
  const xCoordinate = (timeMs: number) => timeMs / maximumTimeMs * (width - 8) + 4;
  const yCoordinate = (value: number) => height - 6 - value / maximumValue * (height - 16);

  context.strokeStyle = borderColor;
  context.lineWidth = 1;
  for (let gridLine = 1; gridLine <= 3; gridLine++) {
    const y = 6 + (height - 12) * gridLine / 4;
    context.beginPath();
    context.moveTo(2, y);
    context.lineTo(width - 2, y);
    context.stroke();
  }

  if (total > 0) {
    context.setLineDash([4, 3]);
    context.strokeStyle = mutedColor;
    context.beginPath();
    context.moveTo(2, yCoordinate(total));
    context.lineTo(width - 2, yCoordinate(total));
    context.stroke();
    context.setLineDash([]);
  }

  if (state.samples.length > 1) {
    const sampleStep = Math.max(1, Math.floor(state.samples.length / 300));
    context.beginPath();
    context.moveTo(xCoordinate(0), yCoordinate(0));
    for (let index = 0; index < state.samples.length; index += sampleStep) {
      const sample = state.samples[index];
      context.lineTo(xCoordinate(sample.activeElapsedMs), yCoordinate(sample[metric]));
    }
    const latestSample = state.samples[state.samples.length - 1];
    context.lineTo(xCoordinate(latestSample.activeElapsedMs), yCoordinate(latestValue));
    context.strokeStyle = accentColor;
    context.lineWidth = 1.5;
    context.stroke();
    context.lineTo(xCoordinate(latestSample.activeElapsedMs), yCoordinate(0));
    context.closePath();
    context.fillStyle = accentColor;
    context.globalAlpha = 0.2;
    context.fill();
    context.globalAlpha = 1;
  }

  context.strokeStyle = mutedColor;
  context.beginPath();
  context.moveTo(xCoordinate(activeTimeMs), 4);
  context.lineTo(xCoordinate(activeTimeMs), height - 4);
  context.stroke();
  if (estimatedRemainingMs > 0) {
    context.setLineDash([3, 3]);
    context.beginPath();
    context.moveTo(xCoordinate(activeTimeMs + estimatedRemainingMs), 4);
    context.lineTo(xCoordinate(activeTimeMs + estimatedRemainingMs), height - 4);
    context.stroke();
    context.setLineDash([]);
  }
}

export function Graph({ caption, metric, runState, rateText }: GraphProps) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const rateRef = useRef<HTMLSpanElement>(null);
  const { applying, pausedSince, summary } = runState;
  const advancing = progressClockRunning(runState);
  const pausedSample = pausedSince ? runState.samples.at(-1) : null;

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !applying) return;
    const paint = () => {
      if (document.hidden) return;
      const total = metric === 'bytesDone' ? runState.totals.bytes : runState.totals.items;
      drawGraph(canvas, runState, metric, total);
      const label = rateText(runState) || '—';
      if (rateRef.current && rateRef.current.textContent !== label) rateRef.current.textContent = label;
    };
    const stopClock = observeGraphClock(document, advancing, paint);
    const resize = new ResizeObserver(paint);
    resize.observe(canvas);
    const theme = window.matchMedia('(prefers-color-scheme: dark)');
    theme.addEventListener('change', paint);
    return () => {
      stopClock();
      resize.disconnect();
      theme.removeEventListener('change', paint);
    };
  }, [advancing, applying, metric, pausedSample, pausedSince, rateText, runState, summary]);

  return (
    <div className="gwrap">
      <span className="gcap">{caption}</span>
      <span className="grate" ref={rateRef} />
      <canvas ref={canvasRef} aria-hidden="true" />
    </div>
  );
}
