export type AcceptanceLevel = 'P0' | 'P1';
export type AcceptanceStatus = 'PASS' | 'FAIL';

export type AcceptanceDomain =
  | 'env'
  | 'streaming'
  | 'web'
  | 'desktop'
  | 'data'
  | 'github'
  | 'security'
  | 'ops';

export type AcceptanceSuite =
  | 'all'
  | 'core'
  | 'web'
  | 'desktop'
  | 'github'
  | 'dorazoom';

export interface AcceptanceCaseReport {
  id: string;
  level: AcceptanceLevel;
  status: AcceptanceStatus;
  measured: string;
  threshold: string;
  duration_ms: number;
  error?: string;
}

export interface AcceptanceReport {
  suite: 'doravoice-atomic-acceptance/v1';
  platform: string;
  total: number;
  passed: number;
  failed: number;
  p0_blockers: number;
  cases: AcceptanceCaseReport[];
}

export interface AcceptanceCaseOutcome {
  measured: string;
  pass?: boolean;
}

export interface AcceptanceCaseDefinition {
  id: string;
  level: AcceptanceLevel;
  domain: AcceptanceDomain;
  suites: AcceptanceSuite[];
  threshold: string;
  run: () => Promise<AcceptanceCaseOutcome>;
}
