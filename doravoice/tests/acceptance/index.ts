import { acRaw01, dataCases } from './data.ts';
import { desktopCases } from './desktop.ts';
import { envCases } from './env.ts';
import { githubCases } from './github.ts';
import { acSvc01, opsCases } from './ops.ts';
import { securityCases } from './security.ts';
import { streamingCases } from './streaming.ts';
import type { AcceptanceCaseDefinition, AcceptanceSuite } from './types.ts';
import { acIos01, acIos02, webCases } from './web.ts';

export const ALL_ACCEPTANCE_CASES: AcceptanceCaseDefinition[] = [
  ...envCases,
  ...streamingCases,
  ...webCases,
  acIos01,
  acIos02,
  ...desktopCases,
  ...dataCases,
  acRaw01,
  ...githubCases,
  ...securityCases,
  ...opsCases,
  acSvc01,
];

export function selectAcceptanceCases(
  suite: AcceptanceSuite,
  caseFilter?: string,
): AcceptanceCaseDefinition[] {
  let list = ALL_ACCEPTANCE_CASES.filter((c) => suite === 'all' || c.suites.includes(suite));
  if (caseFilter) {
    const wanted = new Set(caseFilter.split(',').map((s) => s.trim()).filter(Boolean));
    list = list.filter((c) => wanted.has(c.id));
  }
  return list;
}

export * from './types.ts';
