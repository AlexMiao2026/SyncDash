export type Outcome = 'passed' | 'failed' | 'skipped' | 'stale' | 'partial' | 'reused' | 'blocked' | 'cancelled';
export interface Step {
  name: string;
  status: Outcome | 'running' | 'pending';
  durationMs?: number;
  results?: Record<string, number>;
}

export class Run {
  readonly runId: string;
  constructor(root: string, project: string, fields: {
    preferredMode: 'quick' | 'standard';
    executionMode: string;
    reason?: string;
    stage: string;
    tier: string;
    modules: string[];
    revision: { commit: string; inputFingerprint: string; dirty: boolean };
  });
  openDiagnostics(): { ref: string; write(chunk: string | Buffer): void };
  update(fields: { steps: Step[] }): void;
  finish(status: Outcome, fields: {
    steps: Step[];
    exitCode: number;
    signal?: number;
    reusedFrom?: string;
    results?: Record<string, number>;
  }): void;
}
