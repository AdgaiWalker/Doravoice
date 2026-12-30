import type { LexiconEntry } from '../types/index.ts';

interface CompiledRule {
  pattern: RegExp;
  replacement: string;
  priorityLength: number;
}

function escapeRegExp(input: string): string {
  return input.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function containsAsciiWord(text: string): boolean {
  return /[A-Za-z]/.test(text);
}

function splitCamelCaseTokens(term: string): string[] {
  const tokens = term.match(/[A-Z]+(?=[A-Z][a-z]|\b)|[A-Z]?[a-z]+|[0-9]+/g);
  return tokens ?? [term];
}

export class LexiconHotwordBias {
  private entries: LexiconEntry[];
  private compiledRules: CompiledRule[];

  constructor(entries: LexiconEntry[] = []) {
    this.entries = [];
    this.compiledRules = [];
    this.update(entries);
  }

  update(entries: LexiconEntry[]): void {
    this.entries = entries.map((entry) => ({
      ...entry,
      sources: [...entry.sources],
      homophones: [...entry.homophones],
    }));

    const rules: CompiledRule[] = [];
    const seenKeys = new Set<string>();

    for (const entry of this.entries) {
      const term = entry.term.trim();
      if (!term) continue;

      const homophoneEligible =
        entry.freq >= 2 ||
        entry.sources.includes('correction') ||
        entry.sources.includes('manual');

      if (homophoneEligible) {
        for (const rawAlias of entry.homophones) {
          const alias = rawAlias.trim();
          if (!alias || alias === term) continue;
          const key = `h:${alias}->${term}`;
          if (seenKeys.has(key)) continue;
          seenKeys.add(key);

          const isAscii = containsAsciiWord(alias) && !/[\u4e00-\u9fff]/.test(alias);
          const escaped = escapeRegExp(alias);
          const pattern = isAscii
            ? new RegExp(`(?<![A-Za-z0-9_])${escaped}(?![A-Za-z0-9_])`, 'gi')
            : new RegExp(escaped, 'g');
          rules.push({
            pattern,
            replacement: term,
            priorityLength: alias.length,
          });
        }
      }

      // Case-canonicalize English/mixed terms (e.g., "doravoice" / "dora voice" -> "DoraVoice")
      if (containsAsciiWord(term)) {
        const canonicalKey = `c:${term.toLowerCase()}->${term}`;
        if (!seenKeys.has(canonicalKey)) {
          seenKeys.add(canonicalKey);
          const escapedTerm = escapeRegExp(term);
          const isPureAscii = !/[\u4e00-\u9fff]/.test(term);
          const pattern = isPureAscii
            ? new RegExp(`(?<![A-Za-z0-9_])${escapedTerm}(?![A-Za-z0-9_])`, 'gi')
            : new RegExp(escapedTerm, 'gi');
          rules.push({
            pattern,
            replacement: term,
            priorityLength: term.length,
          });
        }

        // Also match spaced camelCase variants like "dora voice" -> "DoraVoice"
        const camelParts = splitCamelCaseTokens(term);
        if (camelParts.length >= 2 && !/[\u4e00-\u9fff]/.test(term)) {
          const spaced = camelParts.map(escapeRegExp).join('\\s+');
          const spacedKey = `s:${camelParts.join(' ').toLowerCase()}->${term}`;
          if (!seenKeys.has(spacedKey)) {
            seenKeys.add(spacedKey);
            rules.push({
              pattern: new RegExp(`(?<![A-Za-z0-9_])${spaced}(?![A-Za-z0-9_])`, 'gi'),
              replacement: term,
              priorityLength: term.length + camelParts.length - 1,
            });
          }
        }
      }
    }

    // Longest match first so multi-word/multi-char variants win over shorter substrings
    rules.sort((a, b) => b.priorityLength - a.priorityLength);
    this.compiledRules = rules;
  }

  getEntries(): LexiconEntry[] {
    return this.entries;
  }

  getTerms(): string[] {
    return this.entries.map((e) => e.term);
  }

  apply(text: string): string {
    if (!text || this.compiledRules.length === 0) {
      return text;
    }
    let out = text;
    for (const rule of this.compiledRules) {
      out = out.replace(rule.pattern, rule.replacement);
    }
    return out;
  }

  toSherpaHotwordsText(): string {
    if (this.entries.length === 0) {
      return '';
    }
    const lines: string[] = [];
    const seen = new Set<string>();
    for (const entry of this.entries) {
      const term = entry.term.trim();
      if (!term || seen.has(term)) continue;
      seen.add(term);

      const baseScore = entry.sources.includes('correction') ? 2.0 : 1.5;
      const freqBoost = Math.min(2.0, Math.max(0, entry.freq - 1) * 0.25);
      const score = (baseScore + freqBoost).toFixed(1);
      lines.push(`${term} :${score}`);
    }
    return lines.join('\n');
  }
}
