import { randomBytes } from 'node:crypto';
import * as fs from 'node:fs';
import * as path from 'node:path';
import {
  DORAVOICE_EVENT_MAX_BYTES,
  type AuditLogEntry,
  type DeicticFocusResult,
  type DoraVoiceUtterance,
  type PersonalContextEvent,
  type PersonalContextScene,
} from '../types/index.ts';
import { isBlacklistedApp } from './blacklist.ts';
import { appendAtomicLinePOSIX, resolvePersonalContextDir } from './fsSecurity.ts';
import { SecretTextRedactor } from './redactor.ts';

export interface TimelineAlignmentMatch {
  event_id: string;
  modality: string;
  snippet: string;
}

export interface TimelineEpisode {
  index: number;
  start_iso: string;
  end_iso: string;
  app_flow: string[];
  events: PersonalContextEvent[];
}

export interface PersonalContextTimelineResult {
  events: PersonalContextEvent[];
  episodes: TimelineEpisode[];
  alignments_by_event_id: Record<string, TimelineAlignmentMatch[]>;
  bad_lines: number;
  episode_gap_minutes: number;
  align_window_seconds: number;
}

function truncateCodePoints(input: string, maxCodePoints: number): string {
  if (maxCodePoints <= 0 || !input) return '';
  const cps = Array.from(input);
  if (cps.length <= maxCodePoints) return input;
  return cps.slice(0, maxCodePoints).join('');
}

function deriveEventId(utteranceId: string): string {
  const cleaned = utteranceId.replace(/^utt_/, '').replace(/[^a-zA-Z0-9]/g, '').toLowerCase();
  if (cleaned.length >= 12) {
    return `evt_${cleaned.slice(0, 12)}`;
  }
  const pad = randomBytes(6).toString('hex');
  return `evt_${(cleaned + pad).slice(0, 12)}`;
}

function redactScene(scene: PersonalContextScene): { scene: PersonalContextScene; count: number } {
  const nameRes = SecretTextRedactor.redactText(scene.app_name ?? '');
  let total = nameRes.count;
  let safeTitle: string | undefined;

  if (scene.window_title) {
    const trimmed = truncateCodePoints(scene.window_title.trim(), 140);
    if (trimmed.length > 0) {
      const titleRes = SecretTextRedactor.redactText(trimmed);
      total += titleRes.count;
      if (titleRes.redacted.length > 0) {
        safeTitle = titleRes.redacted;
      }
    }
  }

  const out: PersonalContextScene = {
    app_id: scene.app_id ?? '',
    app_name: nameRes.redacted,
  };
  if (safeTitle !== undefined) {
    out.window_title = safeTitle;
  }
  return { scene: out, count: total };
}

function redactFocus(focus: DeicticFocusResult): { focus: DeicticFocusResult; count: number } {
  let total = 0;
  const emphasized = (focus.emphasized_text ?? []).map((item) => {
    const r = SecretTextRedactor.redactText(item);
    total += r.count;
    return r.redacted;
  });
  const notes = (focus.typed_notes ?? []).map((item) => {
    const r = SecretTextRedactor.redactText(item);
    total += r.count;
    return r.redacted;
  });
  const callouts = (focus.callouts ?? []).map((item) => {
    const r = SecretTextRedactor.redactText(item.target_text);
    total += r.count;
    return { step: item.step, target_text: r.redacted };
  });
  const surrounding = SecretTextRedactor.redactText(focus.surrounding_text ?? '');
  total += surrounding.count;

  return {
    focus: {
      emphasized_text: emphasized,
      typed_notes: notes,
      callouts,
      gesture_kinds: [...(focus.gesture_kinds ?? [])],
      surrounding_text: surrounding.redacted,
    },
    count: total,
  };
}

function encodeBoundedEventLine(event: PersonalContextEvent): string | null {
  const serialize = (val: PersonalContextEvent): string => `${JSON.stringify(val)}\n`;

  let line = serialize(event);
  if (Buffer.byteLength(line, 'utf8') <= DORAVOICE_EVENT_MAX_BYTES) {
    return line;
  }

  // Progressive valid-UTF-8 trimming while preserving schema and timestamps
  const clone: PersonalContextEvent = {
    ...event,
    scene: { ...event.scene },
    focus: {
      ...event.focus,
      emphasized_text: [...event.focus.emphasized_text],
      typed_notes: [...event.focus.typed_notes],
      callouts: [...event.focus.callouts],
      gesture_kinds: [...event.focus.gesture_kinds],
    },
  };

  if (clone.focus.surrounding_text) {
    clone.focus.surrounding_text = truncateCodePoints(clone.focus.surrounding_text, 120);
    line = serialize(clone);
    if (Buffer.byteLength(line, 'utf8') <= DORAVOICE_EVENT_MAX_BYTES) {
      return line;
    }
    clone.focus.surrounding_text = '';
  }

  if (clone.scene.window_title) {
    clone.scene.window_title = truncateCodePoints(clone.scene.window_title, 60);
    line = serialize(clone);
    if (Buffer.byteLength(line, 'utf8') <= DORAVOICE_EVENT_MAX_BYTES) {
      return line;
    }
  }

  if (clone.focus.emphasized_text.length > 0) {
    const first = clone.focus.emphasized_text[0] ?? '';
    const cps = Array.from(first);
    let lo = 0;
    let hi = cps.length;
    let best = '';
    while (lo <= hi) {
      const mid = (lo + hi) >> 1;
      const candidate = mid < cps.length ? `${cps.slice(0, mid).join('')}…` : cps.join('');
      clone.focus.emphasized_text = candidate ? [candidate] : [];
      const candidateLine = serialize(clone);
      if (Buffer.byteLength(candidateLine, 'utf8') <= DORAVOICE_EVENT_MAX_BYTES) {
        best = candidateLine;
        lo = mid + 1;
      } else {
        hi = mid - 1;
      }
    }
    if (best) {
      return best;
    }
  }

  // Last resort: drop optional verbose fields and re-fit emphasized_text
  clone.scene.window_title = undefined;
  clone.scene.app_name = truncateCodePoints(clone.scene.app_name, 48);
  clone.focus.typed_notes = [];
  clone.focus.callouts = [];
  if (clone.focus.emphasized_text.length > 0) {
    const first = clone.focus.emphasized_text[0] ?? '';
    const cps = Array.from(first);
    let lo = 0;
    let hi = cps.length;
    let best = '';
    while (lo <= hi) {
      const mid = (lo + hi) >> 1;
      const candidate = mid < cps.length ? `${cps.slice(0, mid).join('')}…` : cps.join('');
      clone.focus.emphasized_text = candidate ? [candidate] : [];
      const candidateLine = serialize(clone);
      if (Buffer.byteLength(candidateLine, 'utf8') <= DORAVOICE_EVENT_MAX_BYTES) {
        best = candidateLine;
        lo = mid + 1;
      } else {
        hi = mid - 1;
      }
    }
    if (best) {
      return best;
    }
  }

  clone.focus.emphasized_text = [];
  line = serialize(clone);
  return Buffer.byteLength(line, 'utf8') <= DORAVOICE_EVENT_MAX_BYTES ? line : null;
}

function parseFlexibleEvent(line: string): PersonalContextEvent | null {
  let raw: unknown;
  try {
    raw = JSON.parse(line);
  } catch {
    return null;
  }
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
    return null;
  }
  const obj = raw as Record<string, unknown>;
  if (
    typeof obj.modality !== 'string' &&
    typeof obj.scene !== 'object' &&
    typeof obj.focus !== 'object'
  ) {
    return null;
  }

  const sceneObj =
    obj.scene && typeof obj.scene === 'object' ? (obj.scene as Record<string, unknown>) : {};
  const focusObj =
    obj.focus && typeof obj.focus === 'object' ? (obj.focus as Record<string, unknown>) : {};

  const calloutsRaw = Array.isArray(focusObj.callouts) ? focusObj.callouts : [];
  const callouts = calloutsRaw
    .map((c, idx) => {
      if (!c || typeof c !== 'object') return null;
      const rec = c as Record<string, unknown>;
      if (typeof rec.target_text !== 'string') return null;
      const step = typeof rec.step === 'number' && Number.isFinite(rec.step) ? rec.step : idx + 1;
      return { step, target_text: rec.target_text };
    })
    .filter((x): x is { step: number; target_text: string } => x !== null);

  const emphasized_text = Array.isArray(focusObj.emphasized_text)
    ? focusObj.emphasized_text.filter((x): x is string => typeof x === 'string')
    : [];
  const typed_notes = Array.isArray(focusObj.typed_notes)
    ? focusObj.typed_notes.filter((x): x is string => typeof x === 'string')
    : [];
  const gesture_kinds = Array.isArray(focusObj.gesture_kinds)
    ? focusObj.gesture_kinds.filter((x): x is string => typeof x === 'string')
    : [];
  const surrounding_text =
    typeof focusObj.surrounding_text === 'string' ? focusObj.surrounding_text : '';

  const app_id = typeof sceneObj.app_id === 'string' ? sceneObj.app_id : '';
  const app_name =
    typeof sceneObj.app_name === 'string' ? sceneObj.app_name : app_id || 'Unknown';
  const window_title =
    typeof sceneObj.window_title === 'string' ? sceneObj.window_title : undefined;

  const redacted_count =
    typeof obj.redacted_count === 'number' && Number.isFinite(obj.redacted_count)
      ? Math.max(0, Math.floor(obj.redacted_count))
      : 0;

  let habit: PersonalContextEvent['habit'];
  if (obj.habit && typeof obj.habit === 'object') {
    const h = obj.habit as Record<string, unknown>;
    if (typeof h.tool === 'string' && typeof h.color === 'string') {
      habit = {
        tool: h.tool,
        color: h.color,
        overrode_preset: Boolean(h.overrode_preset),
      };
    }
  }

  return {
    schema: 'personal-context/v1',
    id:
      typeof obj.id === 'string' && obj.id
        ? obj.id
        : `evt_${randomBytes(6).toString('hex')}`,
    t_start: typeof obj.t_start === 'string' ? obj.t_start : '',
    t_end: typeof obj.t_end === 'string' ? obj.t_end : '',
    modality: typeof obj.modality === 'string' ? obj.modality : 'visual_focus',
    producer: typeof obj.producer === 'string' ? obj.producer : 'unknown',
    scene: {
      app_id,
      app_name,
      ...(window_title !== undefined ? { window_title } : {}),
    },
    intent: typeof obj.intent === 'string' ? obj.intent : '',
    focus: {
      emphasized_text,
      typed_notes,
      callouts,
      gesture_kinds,
      surrounding_text,
    },
    ...(habit !== undefined ? { habit } : {}),
    redacted_count,
    ...(typeof obj.artifact_ref === 'string' ? { artifact_ref: obj.artifact_ref } : {}),
  };
}

function redactedEventCopy(evt: PersonalContextEvent): PersonalContextEvent {
  const safeScene = redactScene(evt.scene);
  const safeFocus = redactFocus(evt.focus);
  return {
    ...evt,
    scene: safeScene.scene,
    focus: safeFocus.focus,
    redacted_count: Math.max(evt.redacted_count, evt.redacted_count + safeScene.count + safeFocus.count),
  };
}

function eventIntervalMs(evt: PersonalContextEvent): { startMs: number; endMs: number } {
  const parsedStart = Date.parse(evt.t_start);
  const startMs = Number.isFinite(parsedStart) ? parsedStart : 0;
  const parsedEnd = Date.parse(evt.t_end);
  const endMs = Number.isFinite(parsedEnd) ? Math.max(startMs, parsedEnd) : startMs;
  return { startMs, endMs };
}

function appLabelFor(evt: PersonalContextEvent): string {
  if (evt.scene.app_name) return evt.scene.app_name;
  if (evt.scene.app_id) return evt.scene.app_id;
  return 'Unknown';
}

function alignmentSnippetFor(evt: PersonalContextEvent): string {
  if (evt.focus.emphasized_text.length > 0) {
    return evt.focus.emphasized_text.slice(0, 2).join(' | ').slice(0, 120);
  }
  if (evt.focus.typed_notes.length > 0 && evt.focus.typed_notes[0]) {
    return evt.focus.typed_notes[0].slice(0, 120);
  }
  return evt.focus.surrounding_text.slice(0, 100);
}

function clusterEpisodes(events: PersonalContextEvent[], gapMinutes = 5): TimelineEpisode[] {
  if (events.length === 0) return [];
  const gapMs = Math.max(1, gapMinutes) * 60_000;
  const sorted = [...events].sort((a, b) => eventIntervalMs(a).startMs - eventIntervalMs(b).startMs);

  const episodes: TimelineEpisode[] = [];
  let currentEndMs = 0;
  let currentStartISO = '';
  let currentEndISO = '';
  let currentFlow: string[] = [];
  let currentEvents: PersonalContextEvent[] = [];

  for (const evt of sorted) {
    const iv = eventIntervalMs(evt);
    const label = appLabelFor(evt);
    if (currentEvents.length === 0 || iv.startMs - currentEndMs > gapMs) {
      if (currentEvents.length > 0) {
        episodes.push({
          index: episodes.length + 1,
          start_iso: currentStartISO,
          end_iso: currentEndISO,
          app_flow: currentFlow,
          events: currentEvents,
        });
      }
      currentEndMs = iv.endMs;
      currentStartISO = evt.t_start;
      currentEndISO = evt.t_end;
      currentFlow = [label];
      currentEvents = [evt];
    } else {
      if (iv.endMs >= currentEndMs) {
        currentEndMs = iv.endMs;
        currentEndISO = evt.t_end;
      }
      if (currentFlow[currentFlow.length - 1] !== label) {
        currentFlow.push(label);
      }
      currentEvents.push(evt);
    }
  }

  if (currentEvents.length > 0) {
    episodes.push({
      index: episodes.length + 1,
      start_iso: currentStartISO,
      end_iso: currentEndISO,
      app_flow: currentFlow,
      events: currentEvents,
    });
  }

  return episodes;
}

function computeCrossModalAlignments(
  events: PersonalContextEvent[],
  windowSeconds = 15,
): Record<string, TimelineAlignmentMatch[]> {
  const clamped = Math.max(0, Math.min(120, windowSeconds));
  if (events.length < 2 || clamped <= 0) return {};
  const winMs = clamped * 1000;
  const intervals = events.map(eventIntervalMs);
  const map: Record<string, TimelineAlignmentMatch[]> = {};

  for (let i = 0; i < events.length; i += 1) {
    const a = events[i]!;
    const ivA = intervals[i]!;
    for (let j = i + 1; j < events.length; j += 1) {
      const b = events[j]!;
      if (a.modality === b.modality) continue;
      const ivB = intervals[j]!;
      if (ivA.startMs - winMs <= ivB.endMs && ivB.startMs - winMs <= ivA.endMs) {
        (map[a.id] ??= []).push({
          event_id: b.id,
          modality: b.modality,
          snippet: alignmentSnippetFor(b),
        });
        (map[b.id] ??= []).push({
          event_id: a.id,
          modality: a.modality,
          snippet: alignmentSnippetFor(a),
        });
      }
    }
  }

  return map;
}

export class PersonalContextWriter {
  static eventsFilePath(contextDir?: string): string {
    return path.join(resolvePersonalContextDir(contextDir), 'events.jsonl');
  }

  static auditFilePath(contextDir?: string): string {
    return path.join(resolvePersonalContextDir(contextDir), 'audit.jsonl');
  }

  static appendSpeechEvent(
    utterance: DoraVoiceUtterance,
    opts?: { contextDir?: string },
  ): PersonalContextEvent | null {
    if (isBlacklistedApp(utterance.scene.app_id, utterance.scene.app_name)) {
      return null;
    }

    const startMs = Date.parse(utterance.t_start);
    const endMs = Date.parse(utterance.t_end);
    const safeEnd =
      Number.isFinite(startMs) && Number.isFinite(endMs) && endMs >= startMs
        ? utterance.t_end
        : utterance.t_start;

    const rawScene: PersonalContextScene =
      utterance.scene.state === 'remote_mobile'
        ? { app_id: '', app_name: '' }
        : {
            app_id: utterance.scene.app_id ?? '',
            app_name: utterance.scene.app_name ?? '',
            window_title: utterance.scene.window_title || undefined,
          };

    const rawFocus: DeicticFocusResult = {
      emphasized_text: utterance.clean_text ? [utterance.clean_text] : [],
      typed_notes: [
        `device:${utterance.device.kind} | chars:${utterance.counts.clean_chars} | utt:${utterance.id}`,
      ],
      callouts: [],
      gesture_kinds: ['voice_stream'],
      surrounding_text: '',
    };

    const safeScene = redactScene(rawScene);
    const safeFocus = redactFocus(rawFocus);

    const event: PersonalContextEvent = {
      schema: 'personal-context/v1',
      id: deriveEventId(utterance.id),
      t_start: utterance.t_start,
      t_end: safeEnd,
      modality: 'speech',
      producer: 'doravoice',
      scene: safeScene.scene,
      intent: 'speech.dictate',
      focus: safeFocus.focus,
      redacted_count:
        Math.max(0, utterance.redacted_count ?? 0) + safeScene.count + safeFocus.count,
    };

    const line = encodeBoundedEventLine(event);
    if (!line) return null;

    const eventsPath = PersonalContextWriter.eventsFilePath(opts?.contextDir);
    try {
      appendAtomicLinePOSIX(eventsPath, line);
      return JSON.parse(line) as PersonalContextEvent;
    } catch {
      return null;
    }
  }

  static appendAudit(entry: AuditLogEntry, opts?: { contextDir?: string }): boolean {
    const normalized: AuditLogEntry = {
      ts: entry.ts || new Date().toISOString(),
      reader: entry.reader || 'doravoice',
      ...(entry.client !== undefined ? { client: entry.client } : {}),
      ...(entry.tool !== undefined ? { tool: entry.tool } : {}),
      ...(entry.since_hours !== undefined ? { since_hours: entry.since_hours } : {}),
      ...(entry.query !== undefined ? { query: SecretTextRedactor.redactText(entry.query).redacted } : {}),
      ...(entry.app_id !== undefined ? { app_id: entry.app_id } : {}),
      ...(entry.modality !== undefined ? { modality: entry.modality } : {}),
      returned_count: entry.returned_count,
    };

    const auditPath = PersonalContextWriter.auditFilePath(opts?.contextDir);
    try {
      appendAtomicLinePOSIX(auditPath, `${JSON.stringify(normalized)}\n`);
      return true;
    } catch {
      return false;
    }
  }

  static readTimeline(opts?: {
    contextDir?: string;
    minutes?: number;
    query?: string;
    withVisual?: boolean;
  }): PersonalContextTimelineResult {
    const contextDir = resolvePersonalContextDir(opts?.contextDir);
    const eventsPath = PersonalContextWriter.eventsFilePath(contextDir);
    let badLines = 0;
    const parsed: Array<{ event: PersonalContextEvent; startMs: number }> = [];

    const cutoffMs =
      typeof opts?.minutes === 'number' && Number.isFinite(opts.minutes) && opts.minutes > 0
        ? Date.now() - opts.minutes * 60_000
        : null;

    const needle = opts?.query?.trim().toLowerCase() ?? '';
    const hasQuery = needle.length > 0;
    const includeVisual = opts?.withVisual !== false;

    if (fs.existsSync(eventsPath)) {
      const content = fs.readFileSync(eventsPath, 'utf8');
      for (const rawLine of content.split('\n')) {
        const trimmed = rawLine.trim();
        if (!trimmed) continue;
        const evt = parseFlexibleEvent(trimmed);
        if (!evt) {
          badLines += 1;
          continue;
        }
        if (isBlacklistedApp(evt.scene.app_id, evt.scene.app_name)) {
          continue;
        }
        if (!includeVisual && evt.modality !== 'speech') {
          continue;
        }
        const iv = eventIntervalMs(evt);
        if (cutoffMs !== null && iv.endMs < cutoffMs) {
          continue;
        }
        const safeEvt = redactedEventCopy(evt);
        if (hasQuery) {
          const haystack = [
            safeEvt.scene.app_id,
            safeEvt.scene.app_name,
            safeEvt.scene.window_title ?? '',
            safeEvt.intent,
            safeEvt.modality,
            safeEvt.focus.emphasized_text.join(' '),
            safeEvt.focus.typed_notes.join(' '),
            safeEvt.focus.callouts.map((c) => c.target_text).join(' '),
            safeEvt.focus.surrounding_text,
          ]
            .join('\n')
            .toLowerCase();
          if (!haystack.includes(needle)) {
            continue;
          }
        }
        parsed.push({ event: safeEvt, startMs: iv.startMs });
      }
    }

    parsed.sort((a, b) => a.startMs - b.startMs);
    const events = parsed.map((p) => p.event);
    const episodes = clusterEpisodes(events, 5);
    const alignments = computeCrossModalAlignments(events, 15);

    PersonalContextWriter.appendAudit(
      {
        ts: new Date().toISOString(),
        reader: 'doravoice',
        client: 'doravoice',
        tool: 'timeline',
        ...(typeof opts?.minutes === 'number' ? { since_hours: opts.minutes / 60 } : {}),
        ...(hasQuery ? { query: opts?.query } : {}),
        ...(!includeVisual ? { modality: 'speech' } : {}),
        returned_count: events.length,
      },
      { contextDir },
    );

    return {
      events,
      episodes,
      alignments_by_event_id: alignments,
      bad_lines: badLines,
      episode_gap_minutes: 5,
      align_window_seconds: 15,
    };
  }
}
