import fs from 'node:fs';
import path from 'node:path';
import {
  ALL_ACCEPTANCE_CASES,
  selectAcceptanceCases,
  type AcceptanceCaseReport,
  type AcceptanceReport,
  type AcceptanceSuite,
} from '../tests/acceptance/index.ts';

const VALID_SUITES = new Set<AcceptanceSuite>([
  'all',
  'core',
  'web',
  'desktop',
  'github',
  'dorazoom',
]);

function parseArgs(argv: string[]): { suite: AcceptanceSuite; caseFilter?: string } {
  let suite: AcceptanceSuite = 'all';
  let caseFilter: string | undefined;

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i]!;
    if (arg === '--suite' && argv[i + 1]) {
      const val = argv[++i]! as AcceptanceSuite;
      if (!VALID_SUITES.has(val)) {
        throw new Error(`Invalid --suite "${val}". Expected one of: ${[...VALID_SUITES].join(', ')}`);
      }
      suite = val;
    } else if (arg.startsWith('--suite=')) {
      const val = arg.slice('--suite='.length) as AcceptanceSuite;
      if (!VALID_SUITES.has(val)) {
        throw new Error(`Invalid --suite "${val}". Expected one of: ${[...VALID_SUITES].join(', ')}`);
      }
      suite = val;
    } else if (arg === '--case' && argv[i + 1]) {
      caseFilter = argv[++i]!;
    } else if (arg.startsWith('--case=')) {
      caseFilter = arg.slice('--case='.length);
    }
  }

  return { suite, caseFilter };
}

async function main(): Promise<void> {
  if (ALL_ACCEPTANCE_CASES.length !== 48) {
    throw new Error(`Expected 48 atomic cases, found ${ALL_ACCEPTANCE_CASES.length}`);
  }

  const { suite, caseFilter } = parseArgs(process.argv.slice(2));
  const selected = selectAcceptanceCases(suite, caseFilter);
  if (selected.length === 0) {
    throw new Error(`No acceptance cases matched suite="${suite}" caseFilter="${caseFilter ?? ''}"`);
  }

  console.log(
    `[verify-atomic] Running ${selected.length} cases (suite=${suite}, platform=${process.platform}-${process.arch})`,
  );

  const results: AcceptanceCaseReport[] = [];
  for (const tc of selected) {
    const t0 = performance.now();
    try {
      const outcome = await tc.run();
      const durationMs = Math.round(performance.now() - t0);
      const passed = outcome.pass !== false;
      const report: AcceptanceCaseReport = {
        id: tc.id,
        level: tc.level,
        status: passed ? 'PASS' : 'FAIL',
        measured: outcome.measured,
        threshold: tc.threshold,
        duration_ms: durationMs,
        ...(passed ? {} : { error: 'Assertion returned pass=false' }),
      };
      results.push(report);
      console.log(`  [${report.status}] ${tc.id} (${tc.level}, ${durationMs}ms): ${outcome.measured}`);
    } catch (err) {
      const durationMs = Math.round(performance.now() - t0);
      const errMsg = err instanceof Error ? err.message : String(err);
      const report: AcceptanceCaseReport = {
        id: tc.id,
        level: tc.level,
        status: 'FAIL',
        measured: 'FAILED',
        threshold: tc.threshold,
        duration_ms: durationMs,
        error: errMsg,
      };
      results.push(report);
      console.error(`  [FAIL] ${tc.id} (${tc.level}, ${durationMs}ms): ${errMsg}`);
    }
  }

  const passedCount = results.filter((r) => r.status === 'PASS').length;
  const failedCount = results.length - passedCount;
  const p0Blockers = results.filter((r) => r.level === 'P0' && r.status !== 'PASS').length;

  const fullReport: AcceptanceReport = {
    suite: 'doravoice-atomic-acceptance/v1',
    platform: `${process.platform}-${process.arch}`,
    total: results.length,
    passed: passedCount,
    failed: failedCount,
    p0_blockers: p0Blockers,
    cases: results,
  };

  const repoRoot = path.resolve(import.meta.dir, '..');
  const outPath = path.join(repoRoot, 'acceptance-report.json');
  fs.writeFileSync(outPath, JSON.stringify(fullReport, null, 2) + '\n', 'utf8');

  console.log(
    `[verify-atomic] Done: ${passedCount}/${results.length} PASS, failed=${failedCount}, p0_blockers=${p0Blockers} -> ${outPath}`,
  );

  const suiteAllComplete = suite === 'all' && !caseFilter ? results.length === 48 : true;
  if (failedCount === 0 && p0Blockers === 0 && suiteAllComplete) {
    process.exit(0);
  } else {
    process.exit(1);
  }
}

main().catch((err) => {
  console.error('[verify-atomic] Fatal runner error:', err);
  process.exit(1);
});
