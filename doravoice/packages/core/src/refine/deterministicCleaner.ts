export const PROTECTED_MODAL_PARTICLES: ReadonlySet<string> = new Set([
  '了',
  '呢',
  '吧',
  '吗',
  '呀',
  '哈',
  '嘛',
  '哦',
  '啦',
  '呗',
]);

export interface DeterministicCleanResult {
  clean_text: string;
  removed_fillers: string[];
  self_corrected: boolean;
}

const LEAD_SLOT_PREFIXES = [
  '约在',
  '定在',
  '改在',
  '安排在',
  '这个',
  '那个',
  '这位',
  '那位',
  '这些',
  '那些',
  '这',
  '那',
  '在',
  '到',
  '去',
  '给',
  '向',
  '对',
  '把',
  '将',
  '用',
  '由',
  '从',
];

const QUANTIFIER_UNITS =
  '(?:点半|点钟|点|号|月|年|天|周|个|次|元|块|分钟|小时|秒|%|岁|楼|层|页|行|条|项|遍|份|台|台|套|版)';

const CORRECTION_MARKER_RE =
  /([^。！？!?]+?)([，,\s]*)(啊不对应该是|不对应该是|啊不对是|啊不对|不对是|不对|说错了是|说错了|应该是)[，,\s]*([^。！？!?]+)/;

const MODAL_ONLY_RE = /^[呀啊吧呢嘛哦啦吗的了哈呗]+[，,、。！？!?\s]*$/;
const NON_CORRECTION_PREFIX_RE = /(?:这个|那个|这|那|这样|那样|它|你|我|他|她|说|做得|想得)$/;

const NOT_A_BUT_B_RE =
  /([^。！？!?]*?)不是([^，,。！？!?]+)[，,\s]+(?:而是|是)[，,\s]*([^。！？!?]+)/;

function stripPauseMarkers(text: string): string {
  // Preserve space if marker sits between two ASCII word characters
  return text
    .replace(/([A-Za-z0-9])\[pause:\d+ms\]([A-Za-z0-9])/g, '$1 $2')
    .replace(/\[pause:\d+ms\]/g, '');
}

function isProtectedModalEnd(before: string, particle: string, after: string): boolean {
  if (!PROTECTED_MODAL_PARTICLES.has(particle)) {
    return false;
  }
  const atClauseEnd = after.length === 0 || /^[。！？!?，,、；;\s]/.test(after);
  return before.length > 0 && atClauseEnd;
}

function stripHesitationFillers(
  text: string,
): { text: string; removed: string[] } {
  const removed: string[] = [];
  let out = text;

  // 1. Standalone hesitation reduplications: 那个那个 / 就是就是 / 这个这个
  //    Also matches when immediately preceded by 这个/那个 (e.g. "这个就是就是，...")
  let redupChanged = true;
  while (redupChanged) {
    redupChanged = false;
    out = out.replace(
      /(^|[，,、；;\s]|这个|那个)(那个那个|就是就是|这个这个)(?=$|[，,、；;。！？!?\s])/g,
      (_match, lead: string, filler: string) => {
        removed.push(filler);
        redupChanged = true;
        return lead;
      },
    );
  }

  // 2. Leading hesitation particle clusters (not followed by "不对")
  let changed = true;
  while (changed) {
    changed = false;
    out = out.replace(
      /^([嗯啊呃唔噢额]+)(?!不对)([，,、\s]+|$)/,
      (_match, filler: string, sep: string) => {
        // If the entire utterance is a protected particle, keep (none of 嗯啊呃唔噢额 are in PROTECTED_MODAL_PARTICLES,
        // but guard against trailing "啊" if someone checks)
        if (!sep && out.length === filler.length && isProtectedModalEnd('', filler, '')) {
          return _match;
        }
        removed.push(filler);
        changed = true;
        return '';
      },
    );
  }

  // 3. Comma/space-wrapped hesitation particles (e.g., "好的，嗯，明天见"), never before "不对"
  out = out.replace(
    /([，,、；;\s])([嗯啊呃唔噢额]+)(?!不对)(?=$|[，,、；;。！？!?\s])/g,
    (_match, lead: string, filler: string, offset: number, full: string) => {
      const before = full.slice(0, offset);
      const after = full.slice(offset + lead.length + filler.length);
      if (filler.length === 1 && isProtectedModalEnd(before, filler, after)) {
        return _match;
      }
      removed.push(filler);
      return lead;
    },
  );

  // Collapse orphan commas/spaces left after filler removal
  out = out
    .replace(/^[，,、\s]+/, '')
    .replace(/([，,、])\s*[，,、]+/g, '$1')
    .replace(/[，,、]+(?=[。！？!?]|$)/g, '');

  const solo = out.trim().match(/^(那个嗯+|嗯那个|那个|就是|这个)[。！？!?.,，、；;\s]*$/);
  if (solo) {
    removed.push(solo[1]!);
    return { text: '', removed };
  }
  return { text: out, removed };
}

function commonSuffixLength(a: string, b: string): number {
  let i = 0;
  const max = Math.min(a.length, b.length);
  while (i < max && a[a.length - 1 - i] === b[b.length - 1 - i]) {
    i += 1;
  }
  return i;
}

function resolveClauseReplacement(clause: string, replacement: string): string {
  const c = clause.trim();
  const y = replacement.trim();
  if (!c) return y;
  if (!y) return c;

  // 1. Check if Y starts with a multi-char prefix (len >= 2) that appears in C (e.g. "发给小张" -> "发给小李")
  for (let prefixLen = Math.min(4, y.length); prefixLen >= 2; prefixLen -= 1) {
    const yPrefix = y.slice(0, prefixLen);
    const idx = c.lastIndexOf(yPrefix);
    if (idx !== -1) {
      const startsInsideAsciiWord =
        /[A-Za-z0-9]/.test(yPrefix[0]!) && idx > 0 && /[A-Za-z0-9]/.test(c[idx - 1]!);
      if (!startsInsideAsciiWord) {
        return c.slice(0, idx) + y;
      }
    }
  }

  // 2. Check quantifier+unit slot alignment (e.g. "明天下午两点" + "三点半开会" -> "明天下午三点半开会")
  const yQuantRe = new RegExp(`^[一二两三四五六七八九十百千万0-9]+(${QUANTIFIER_UNITS})`);
  const yQuantMatch = y.match(yQuantRe);
  if (yQuantMatch) {
    const rawUnit = yQuantMatch[1]!;
    const unitPattern =
      rawUnit === '点半' || rawUnit === '点钟' || rawUnit === '点'
        ? '(?:点半|点钟|点)'
        : rawUnit;
    const cQuantRe = new RegExp(
      `[一二两三四五六七八九十百千万0-9]+${unitPattern}(?=[^一二两三四五六七八九十百千万0-9]|$)`,
      'g',
    );
    let lastMatch: RegExpExecArray | null = null;
    let m: RegExpExecArray | null;
    while ((m = cQuantRe.exec(c)) !== null) {
      lastMatch = m;
    }
    if (lastMatch && lastMatch.index !== undefined) {
      return c.slice(0, lastMatch.index) + y;
    }
  }

  // 3. Check 1-char parallel head token near end of C (e.g. "约在周三" + "周四下午三点", "发给小张" + "小李")
  const yFirst = y[0]!;
  if (/[\u4e00-\u9fff]/.test(yFirst)) {
    const searchStart = Math.max(0, c.length - 5);
    const idx = c.indexOf(yFirst, searchStart);
    if (idx !== -1 && c.length - idx <= 4) {
      return c.slice(0, idx) + y;
    }
  }

  // 4. Preserve lead determiner/preposition prefix if C starts with one and Y shares suffix or is noun/time phrase
  for (const prefix of LEAD_SLOT_PREFIXES) {
    if (c.startsWith(prefix) && c.length > prefix.length && !y.startsWith(prefix)) {
      if (c.startsWith(`${prefix} `)) {
        return `${prefix} ${y}`;
      }
      if (commonSuffixLength(c, y) >= 1 || prefix.length >= 2) {
        return prefix + y;
      }
    }
  }

  return y;
}

function resolveSelfCorrections(
  text: string,
): { text: string; self_corrected: boolean } {
  let out = text;
  let selfCorrected = false;

  // Handle "不是X，(而)?是Y"
  for (let guard = 0; guard < 8; guard += 1) {
    const m = out.match(NOT_A_BUT_B_RE);
    if (!m || m.index === undefined) break;
    const prefix = m[1] ?? '';
    const y = (m[3] ?? '').trim();
    const replacement = prefix.trim().length > 0 ? `${prefix}${y}` : y;
    out = out.slice(0, m.index) + replacement + out.slice(m.index + m[0].length);
    selfCorrected = true;
  }

  // Handle "X，啊不对Y" / "X，不对Y" / "X，说错了Y" / "X，应该是Y"
  let searchFrom = 0;
  for (let guard = 0; guard < 8; guard += 1) {
    const slice = out.slice(searchFrom);
    const m = slice.match(CORRECTION_MARKER_RE);
    if (!m || m.index === undefined) break;
    const matchStart = searchFrom + m.index;
    const fullBefore = m[1]!;
    const sepBefore = m[2]!;
    const marker = m[3]!;
    const y = m[4]!.trim();

    if (marker === '不对') {
      const yCompact = y.replace(/[，,、。！？!?\s]/g, '');
      const isModalTail = MODAL_ONLY_RE.test(y);
      const isTooShort = yCompact.length < 2 && !/[0-9A-Za-z]/.test(yCompact);
      const isAttachedDemonstrative =
        sepBefore.length === 0 && NON_CORRECTION_PREFIX_RE.test(fullBefore.trim());
      if (isModalTail || isTooShort || isAttachedDemonstrative) {
        searchFrom = matchStart + m[1]!.length + m[2]!.length + marker.length;
        continue;
      }
    }

    // Preserve earlier comma-separated clauses before the corrected clause
    const lastCommaIdx = Math.max(fullBefore.lastIndexOf('，'), fullBefore.lastIndexOf(','));
    let headClauses = '';
    let targetClause = fullBefore;
    if (lastCommaIdx !== -1) {
      headClauses = fullBefore.slice(0, lastCommaIdx + 1);
      targetClause = fullBefore.slice(lastCommaIdx + 1);
    }

    const resolved = resolveClauseReplacement(targetClause, y);
    const merged = `${headClauses}${resolved}`;
    out = out.slice(0, matchStart) + merged + out.slice(matchStart + m[0].length);
    searchFrom = 0;
    selfCorrected = true;
  }

  return { text: out, self_corrected: selfCorrected };
}

function normalizePunctuationAndItn(text: string): string {
  let out = text.trim();
  if (!out) return '';

  // Normalize comma/question/exclamation between or following CJK characters
  out = out
    .replace(/([\u4e00-\u9fff])[ \t]*,[ \t]*([\u4e00-\u9fffA-Za-z0-9])/g, '$1，$2')
    .replace(/([\u4e00-\u9fff])[ \t]*\?/g, '$1？')
    .replace(/([\u4e00-\u9fff])[ \t]*!/g, '$1！')
    .replace(/([\u4e00-\u9fff])[ \t]*\.$/g, '$1。')
    .replace(/[ \t]+([，。！？；：、])/g, '$1')
    .replace(/([，。！？；：、])[ \t]+(?=[\u4e00-\u9fff])/g, '$1')
    .replace(/\s{2,}/g, ' ')
    .trim();

  // Safe ITN: "百分之二十" -> "20%"
  const cnDigits: Record<string, number> = {
    零: 0,
    一: 1,
    二: 2,
    两: 2,
    三: 3,
    四: 4,
    五: 5,
    六: 6,
    七: 7,
    八: 8,
    九: 9,
  };
  out = out.replace(/百分之([零一二两三四五六七八九十0-9]+)/g, (full, numStr: string) => {
    if (/^\d+$/.test(numStr)) return `${numStr}%`;
    if (numStr === '十') return '10%';
    if (numStr.length === 2 && numStr[0] === '十' && cnDigits[numStr[1]!] !== undefined) {
      return `${10 + cnDigits[numStr[1]!]!}%`;
    }
    if (numStr.length === 2 && numStr[1] === '十' && cnDigits[numStr[0]!] !== undefined) {
      return `${cnDigits[numStr[0]!]! * 10}%`;
    }
    if (
      numStr.length === 3 &&
      numStr[1] === '十' &&
      cnDigits[numStr[0]!] !== undefined &&
      cnDigits[numStr[2]!] !== undefined
    ) {
      return `${cnDigits[numStr[0]!]! * 10 + cnDigits[numStr[2]!]!}%`;
    }
    if (numStr.length === 1 && cnDigits[numStr] !== undefined) {
      return `${cnDigits[numStr]!}%`;
    }
    return full;
  });

  if (out.length > 0 && !/[。！？!?.…]$/.test(out)) {
    const hasCjk = /[\u4e00-\u9fff]/.test(out);
    out += hasCjk ? '。' : '.';
  }

  return out;
}

export class DeterministicCleaner {
  static clean(raw: string): DeterministicCleanResult {
    if (!raw || !raw.trim()) {
      return { clean_text: '', removed_fillers: [], self_corrected: false };
    }

    const noPause = stripPauseMarkers(raw);
    const fillerRes = stripHesitationFillers(noPause);
    const corrRes = resolveSelfCorrections(fillerRes.text);
    const clean_text = normalizePunctuationAndItn(corrRes.text);

    return {
      clean_text,
      removed_fillers: fillerRes.removed,
      self_corrected: corrRes.self_corrected,
    };
  }
}
