export type Outcome = 'passed' | 'failed' | 'skipped' | 'stale' | 'partial' | 'reused' | 'blocked';
export interface Step {
  name: string;
  status: Outcome | 'running' | 'pending';
  durationMs?: number;
}

export class Run {
  readonly runId: string;
  constructor(root: string, project: string, fields: {
    stage: string;
    tier: string;
    modules: string[];
    revision: { commit: string; inputFingerprint: string; dirty: boolean };
  });
  update(fields: { steps: Step[] }): void;
  finish(status: Outcome, fields: {
    steps: Step[];
    exitCode: number;
    results?: Record<string, number>;
  }): void;
}
