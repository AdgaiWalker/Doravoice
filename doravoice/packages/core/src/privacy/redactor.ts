export type SecretRedactionCategory =
  | 'apiKey'
  | 'jwt'
  | 'credentialAssignment'
  | 'privateKey'
  | 'email'
  | 'phoneNumber';

export interface SecretTextSpan {
  category: SecretRedactionCategory;
  start: number;
  length: number;
  matchedText: string;
}

interface PatternRule {
  category: SecretRedactionCategory;
  regex: RegExp;
  redactGroup: number;
  valueGroup: number | null;
}

const RULES: PatternRule[] = [
  // 0: PEM private key headers
  {
    category: 'privateKey',
    regex: /-----BEGIN (?:RSA |EC |DSA |OPENSSH |PGP |ENCRYPTED )?PRIVATE KEY-----/gd,
    redactGroup: 0,
    valueGroup: null,
  },
  // 1: JWT tokens (3 dot-separated base64url segments starting with eyJ)
  {
    category: 'jwt',
    regex: /\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b/gd,
    redactGroup: 0,
    valueGroup: null,
  },
  // 2: Anthropic API keys
  {
    category: 'apiKey',
    regex: /\bsk-ant-[A-Za-z0-9_-]{16,}\b/gd,
    redactGroup: 0,
    valueGroup: null,
  },
  // 3: OpenAI / Stripe style secret keys
  {
    category: 'apiKey',
    regex: /\bsk-(?:proj-|live-|test-|svcacct-)?[A-Za-z0-9_-]{20,}\b/gd,
    redactGroup: 0,
    valueGroup: null,
  },
  // 4: GitHub personal access tokens & fine-grained PATs
  {
    category: 'apiKey',
    regex: /\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b/gd,
    redactGroup: 0,
    valueGroup: null,
  },
  // 5: AWS Access Key IDs
  {
    category: 'apiKey',
    regex: /\b(?:AKIA|ASIA)[0-9A-Z]{16}\b/gd,
    redactGroup: 0,
    valueGroup: null,
  },
  // 6: Google API keys
  {
    category: 'apiKey',
    regex: /\bAIza[0-9A-Za-z_-]{30,40}\b/gd,
    redactGroup: 0,
    valueGroup: null,
  },
  // 7: Slack tokens
  {
    category: 'apiKey',
    regex: /\bxox[baprs]-[0-9A-Za-z-]{10,}\b/gd,
    redactGroup: 0,
    valueGroup: null,
  },
  // 8: Bearer tokens
  {
    category: 'credentialAssignment',
    regex: /\bBearer\s+([A-Za-z0-9._~+/=-]{12,})/gd,
    redactGroup: 0,
    valueGroup: 1,
  },
  // 9: Credential assignments (api_key=..., token=..., secret=..., password=...)
  {
    category: 'credentialAssignment',
    regex: /\b(?:api[_-]?key|access[_-]?token|auth[_-]?token|refresh[_-]?token|client[_-]?secret|token|secret|password|passwd|pwd)\s*[:=]\s*["']?([^\s"',;)}\]]{6,})["']?/gid,
    redactGroup: 1,
    valueGroup: 1,
  },
  // 10: Email addresses
  {
    category: 'email',
    regex: /\b[A-Za-z0-9._%+-]{1,64}@[A-Za-z0-9.-]+\.[A-Za-z]{2,12}\b/gd,
    redactGroup: 0,
    valueGroup: null,
  },
  // 11: Phone numbers (international / North American / formatted mobile)
  {
    category: 'phoneNumber',
    regex: /(?<![\w.])(?:\+\d{1,3}[\s.-]?)?(?:\(\d{2,4}\)[\s.-]?|\d{3}[\s.-])\d{3,4}[\s.-]\d{4}(?![\w.])/gd,
    redactGroup: 0,
    valueGroup: null,
  },
  // 12: 11-digit mobile numbers (e.g. +86 13800138000 or 13800138000)
  {
    category: 'phoneNumber',
    regex: /(?<![\d.])(?:\+86[\s-]?)?1[3-9]\d{2}[\s-]?\d{3}[\s-]?\d{4}(?![\d.])/gd,
    redactGroup: 0,
    valueGroup: null,
  },
];

const NON_SECRET_CODE_TOKENS = new Set([
  'true',
  'false',
  'nil',
  'null',
  'none',
  'undefined',
  'nan',
  'string',
  'int',
  'integer',
  'bool',
  'boolean',
  'double',
  'float',
  'data',
  'any',
  'object',
  'void',
  'error',
  'optional',
  'array',
  'dict',
  'required',
  'public',
  'private',
  'internal',
  'static',
  'return',
  'import',
]);

const NON_EMAIL_ASSET_EXTENSIONS = new Set([
  'png',
  'jpg',
  'jpeg',
  'gif',
  'svg',
  'webp',
  'ico',
  'pdf',
  'swift',
  'json',
  'yaml',
  'yml',
]);

function normalizeOCRLookalikesPreservingUTF16(text: string): string {
  let needsNorm = false;
  for (let i = 0; i < text.length; i += 1) {
    const u = text.charCodeAt(i);
    if (u === 0x00d8 || u === 0x00f8 || u === 0x2013 || u === 0x2014 || u === 0x2212) {
      needsNorm = true;
      break;
    }
  }
  if (!needsNorm) return text;

  const chars = new Array<string>(text.length);
  for (let i = 0; i < text.length; i += 1) {
    const u = text.charCodeAt(i);
    if (u === 0x00d8 || u === 0x00f8) {
      chars[i] = '0';
    } else if (u === 0x2013 || u === 0x2014 || u === 0x2212) {
      chars[i] = '-';
    } else {
      chars[i] = text[i]!;
    }
  }
  return chars.join('');
}

function ruleCandidateMask(scanText: string): number {
  const len = scanText.length;
  if (len < 6) return 0;

  let hasAt = false;
  let hasDot = false;
  let hasColonOrEq = false;
  let hasDash = false;
  let hasUnderscore = false;
  let digitCount = 0;

  for (let i = 0; i < len; i += 1) {
    const c = scanText.charCodeAt(i);
    if (c >= 0x30 && c <= 0x39) {
      digitCount += 1;
    } else if (c === 0x40) {
      hasAt = true;
    } else if (c === 0x2e) {
      hasDot = true;
    } else if (c === 0x3a || c === 0x3d) {
      hasColonOrEq = true;
    } else if (c === 0x2d) {
      hasDash = true;
    } else if (c === 0x5f) {
      hasUnderscore = true;
    }
  }

  let mask = 0;
  // 0: PEM private key
  if (hasDash && len >= 24 && scanText.includes('BEGIN ')) mask |= 1 << 0;
  // 1: JWT
  if (hasDot && len >= 28 && scanText.includes('eyJ')) mask |= 1 << 1;
  // 2: Anthropic API key
  if (hasDash && len >= 23 && scanText.includes('sk-ant-')) mask |= 1 << 2;
  // 3: OpenAI / Stripe key
  if (hasDash && len >= 23 && scanText.includes('sk-')) mask |= 1 << 3;
  // 4: GitHub token
  if (hasUnderscore && len >= 24 && (scanText.includes('gh') || scanText.includes('github_pat_'))) {
    mask |= 1 << 4;
  }
  // 5: AWS Access Key ID
  if (len >= 20 && (scanText.includes('AKIA') || scanText.includes('ASIA'))) mask |= 1 << 5;
  // 6: Google API key
  if (len >= 34 && scanText.includes('AIza')) mask |= 1 << 6;
  // 7: Slack token
  if (hasDash && len >= 15 && scanText.includes('xox')) mask |= 1 << 7;
  // 8: Bearer token
  if (len >= 19 && scanText.includes('Bearer')) mask |= 1 << 8;
  // 9: Credential assignment
  if (hasColonOrEq && len >= 10) {
    const lower = scanText.toLowerCase();
    if (
      lower.includes('key') ||
      lower.includes('tok') ||
      lower.includes('sec') ||
      lower.includes('pas') ||
      lower.includes('pwd')
    ) {
      mask |= 1 << 9;
    }
  }
  // 10: Email address
  if (hasAt && hasDot) mask |= 1 << 10;
  // 11: Phone (international / formatted)
  if (digitCount >= 10) mask |= 1 << 11;
  // 12: Phone (11-digit mobile)
  if (digitCount >= 11) mask |= 1 << 12;

  return mask;
}

function isISODateASCII(value: string): boolean {
  return /^\d{4}-\d{2}-\d{2}$/.test(value);
}

function isValidSecret(category: SecretRedactionCategory, value: string): boolean {
  switch (category) {
    case 'credentialAssignment': {
      const trimmed = value.trim();
      if (trimmed.length < 6) return false;
      const lower = trimmed.toLowerCase();
      if (NON_SECRET_CODE_TOKENS.has(lower)) return false;
      if (trimmed.includes('(') || trimmed.includes(')') || trimmed.includes('->')) {
        return false;
      }
      if (
        lower.startsWith('self.') ||
        lower.startsWith('this.') ||
        lower.startsWith('props.') ||
        lower.startsWith('process.env.')
      ) {
        return false;
      }
      const hasDigit = /\d/.test(trimmed);
      const hasSymbol = /[^\p{L}\p{N}]/u.test(trimmed);
      if (!hasDigit && !hasSymbol && trimmed.length < 12) {
        return false;
      }
      return true;
    }
    case 'email': {
      const dotIndex = value.lastIndexOf('.');
      if (dotIndex < 0) return false;
      const ext = value.slice(dotIndex + 1).toLowerCase();
      if (NON_EMAIL_ASSET_EXTENSIONS.has(ext)) return false;
      return true;
    }
    case 'phoneNumber': {
      const digits = value.replace(/\D/g, '');
      if (digits.length < 10 || digits.length > 15) return false;
      const dotParts = value.split('.');
      if (dotParts.length === 4 && dotParts.every((p) => p.length > 0 && /^\d+$/.test(p))) {
        return false;
      }
      if (isISODateASCII(value)) {
        return false;
      }
      return true;
    }
    case 'apiKey':
    case 'jwt':
    case 'privateKey':
      return true;
  }
}

function mergeOverlappingSpans(spans: SecretTextSpan[], originalText: string): SecretTextSpan[] {
  if (spans.length <= 1) return spans;
  const sorted = [...spans].sort((a, b) => {
    if (a.start !== b.start) return a.start - b.start;
    return b.length - a.length;
  });

  const merged: SecretTextSpan[] = [];
  for (const span of sorted) {
    const spanStart = span.start;
    const spanEnd = spanStart + span.length;
    const last = merged[merged.length - 1];
    if (last) {
      const lastStart = last.start;
      const lastEnd = lastStart + last.length;
      if (spanStart < lastEnd) {
        if (spanEnd > lastEnd) {
          const unionLen = spanEnd - lastStart;
          merged[merged.length - 1] = {
            category: last.category,
            start: lastStart,
            length: unionLen,
            matchedText: originalText.slice(lastStart, spanEnd),
          };
        }
        continue;
      }
    }
    merged.push(span);
  }
  return merged;
}

export class SecretTextRedactor {
  static detectSpans(text: string): SecretTextSpan[] {
    if (!text || Buffer.byteLength(text, 'utf8') < 6) {
      return [];
    }

    const scanText = normalizeOCRLookalikesPreservingUTF16(text);
    const candidateMask = ruleCandidateMask(scanText);
    if (candidateMask === 0) return [];

    const rawSpans: SecretTextSpan[] = [];

    for (let index = 0; index < RULES.length; index += 1) {
      if ((candidateMask & (1 << index)) === 0) continue;
      const rule = RULES[index]!;
      rule.regex.lastIndex = 0;

      let match: RegExpExecArray | null;
      while ((match = rule.regex.exec(scanText)) !== null) {
        const indices = (
          match as RegExpExecArray & { indices?: Array<[number, number] | undefined> }
        ).indices;
        const targetBounds = indices?.[rule.redactGroup];
        if (!targetBounds) continue;
        const [start, end] = targetBounds;
        const length = end - start;
        if (length <= 0) continue;

        let validationValue: string;
        if (rule.valueGroup !== null) {
          const valBounds = indices?.[rule.valueGroup];
          if (!valBounds || valBounds[1] <= valBounds[0]) continue;
          validationValue = scanText.slice(valBounds[0], valBounds[1]);
        } else {
          validationValue = scanText.slice(start, end);
        }

        if (!isValidSecret(rule.category, validationValue)) continue;

        rawSpans.push({
          category: rule.category,
          start,
          length,
          matchedText: text.slice(start, end),
        });
      }
    }

    return mergeOverlappingSpans(rawSpans, text);
  }

  static redactText(text: string): { redacted: string; count: number } {
    if (!text) return { redacted: text, count: 0 };
    const spans = SecretTextRedactor.detectSpans(text);
    if (spans.length === 0) return { redacted: text, count: 0 };

    let out = text;
    for (let i = spans.length - 1; i >= 0; i -= 1) {
      const span = spans[i]!;
      const safeStart = Math.max(0, Math.min(span.start, out.length));
      const safeEnd = Math.max(safeStart, Math.min(safeStart + span.length, out.length));
      if (safeEnd <= safeStart) continue;
      out = `${out.slice(0, safeStart)}[REDACTED:${span.category}]${out.slice(safeEnd)}`;
    }
    return { redacted: out, count: spans.length };
  }
}
