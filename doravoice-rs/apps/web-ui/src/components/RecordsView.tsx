import { useEffect, useId, useMemo, useRef, useState } from 'react';
import type {
  DoraVoiceUtterance,
  StatsLedger,
  StyleMode,
} from '../types/doravoice.ts';
import {
  formatFriendlyClock,
  formatFriendlyDayGroup,
  formatFriendlyDuration,
} from '../utils/jargonGuard.ts';

const STYLE_LABELS: Record<StyleMode, string> = {
  chat_casual: '聊天',
  agent_code: '代码',
  document_formal: '文档',
  raw_verbatim: '原话',
};

export interface RecordsViewProps {
  inTauri: boolean;
  stats: StatsLedger | null;
  utterances: DoraVoiceUtterance[];
  loadingHistory: boolean;
  searchQuery: string;
  onSearchQueryChange: (q: string) => void;
  onSearchSubmit: (q: string) => void;
  recordingState: 'idle' | 'recording' | 'settling';
  committedPrefix: string;
  provisionalText: string;
  pendingCount: number;
  syncingOffline: boolean;
  online: boolean;
  onDrainOffline: () => void;
  onPrimaryMicToggle: () => void;
  onCancelRecording: () => void;
  onCopyText: (text: string, id: string) => void;
  copiedId: string | null;
  audioUrls: Record<string, string>;
  loadingAudioId: string | null;
  onPlayAudio: (id: string) => void;
  onExport: (format: 'md' | 'jsonl' | 'csv') => void;
}

export function RecordsView({
  inTauri,
  stats,
  utterances,
  loadingHistory,
  searchQuery,
  onSearchQueryChange,
  onSearchSubmit,
  recordingState,
  committedPrefix,
  provisionalText,
  pendingCount,
  syncingOffline,
  online,
  onDrainOffline,
  onPrimaryMicToggle,
  onCancelRecording,
  onCopyText,
  copiedId,
  audioUrls,
  loadingAudioId,
  onPlayAudio,
  onExport,
}: RecordsViewProps) {
  const searchLabelId = useId();
  const listRef = useRef<HTMLDivElement | null>(null);
  const lastCompositionEndRef = useRef<number>(-1);
  const lastUserScrollRef = useRef<number>(0);
  const isPinnedBottomRef = useRef<boolean>(true);
  const [searchDirty, setSearchDirty] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);

  const grouped = useMemo(() => {
    const map = new Map<string, DoraVoiceUtterance[]>();
    for (const u of utterances) {
      const key = formatFriendlyDayGroup(u.t_start);
      const bucket = map.get(key);
      if (bucket) bucket.push(u);
      else map.set(key, [u]);
    }
    return Array.from(map.entries());
  }, [utterances]);

  const todayChars = stats?.today.clean_chars ?? 0;
  const todayDuration = stats?.today.duration_ms ?? 0;
  const lifetimeChars = stats?.lifetime.clean_chars ?? 0;
  const lifetimeDuration = stats?.lifetime.duration_ms ?? 0;
  const liveText = `${committedPrefix}${provisionalText}`.trim();

  const handleSearchKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key !== 'Enter') return;
    if (e.nativeEvent.isComposing || e.keyCode === 229) {
      e.preventDefault();
      return;
    }
    const now = performance.now();
    if (lastCompositionEndRef.current >= 0 && now - lastCompositionEndRef.current < 500) {
      e.preventDefault();
      lastCompositionEndRef.current = -1;
    }
  };

  const handleListScroll = () => {
    const el = listRef.current;
    if (!el) return;
    const distFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    // Update cooldown timestamp after computing pin state (40px + 150ms contract).
    lastUserScrollRef.current = performance.now();
    isPinnedBottomRef.current = distFromBottom <= 40;
  };

  useEffect(() => {
    const el = listRef.current;
    if (!el || !liveText || !isPinnedBottomRef.current) return;
    if (performance.now() - lastUserScrollRef.current < 150) return;
    el.scrollTop = el.scrollHeight;
  }, [liveText]);

  return (
    <div className="flex flex-1 flex-col gap-4">
      {/* Single-line minimal tabular ledger */}
      <section
        aria-label="时长与字数账本"
        className="dv-divider flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1.5 pb-3 text-[13px]"
      >
        <div className="flex flex-wrap items-baseline gap-x-2 gap-y-1">
          <span style={{ color: 'var(--dv-ink-muted)' }}>今日</span>
          <span className="ux-tabular font-semibold" style={{ color: 'var(--dv-accent)' }}>
            {formatFriendlyDuration(todayDuration)}
          </span>
          <span className="ux-tabular font-semibold" style={{ color: 'var(--dv-accent)' }}>
            {todayChars} 字
          </span>
        </div>

        <div className="flex flex-wrap items-baseline gap-x-2 gap-y-1">
          <span style={{ color: 'var(--dv-ink-muted)' }}>累计原声</span>
          <span className="ux-tabular font-medium">
            {formatFriendlyDuration(lifetimeDuration)}
          </span>
          <span className="ux-tabular font-medium">{lifetimeChars} 字</span>
        </div>
      </section>

      {pendingCount > 0 && (
        <div className="flex items-center justify-between gap-2 text-[12px]">
          <span style={{ color: 'var(--dv-warn)' }}>
            <span className="ux-tabular">{pendingCount}</span> 条离线记录待上传
          </span>
          <button
            type="button"
            onClick={onDrainOffline}
            disabled={!online || syncingOffline}
            className="dv-subtle-btn min-h-[36px] min-w-[44px] rounded-lg px-3 text-[12px] font-medium disabled:opacity-50"
          >
            {syncingOffline ? '上传中' : '立即上传'}
          </button>
        </div>
      )}

      {/* Active live text surface appears only when recording or live text present */}
      {(recordingState !== 'idle' || liveText) && (
        <section
          aria-live="polite"
          className="dv-divider pb-3"
        >
          <div className="mb-1.5 flex items-center justify-between gap-2">
            <span className="text-[12px] font-medium" style={{ color: 'var(--dv-ink-muted)' }}>
              {recordingState === 'recording'
                ? '正在聆听'
                : recordingState === 'settling'
                  ? '正在上屏'
                  : '刚刚说出'}
            </span>
            {liveText && (
              <button
                type="button"
                onClick={() => onCopyText(liveText, 'live')}
                className="dv-ghost-btn min-h-[36px] min-w-[44px] rounded-md px-2 text-[12px] font-medium"
              >
                {copiedId === 'live' ? '已复制' : '复制'}
              </button>
            )}
          </div>
          <p className="whitespace-pre-wrap break-words text-[16px] leading-relaxed">
            <span>{committedPrefix}</span>
            <span style={{ color: 'var(--dv-ink-subtle)' }}>{provisionalText}</span>
          </p>
        </section>
      )}

      {/* Mobile / pure browser touch-friendly recording control */}
      {!inTauri && (
        <section className="flex items-center gap-2">
          {recordingState === 'recording' && (
            <button
              type="button"
              onClick={onCancelRecording}
              className="dv-subtle-btn min-h-[44px] min-w-[56px] rounded-xl px-4 text-[13px] font-medium"
            >
              取消
            </button>
          )}
          <button
            type="button"
            onClick={onPrimaryMicToggle}
            className="ux-btn-squish flex min-h-[44px] flex-1 items-center justify-center gap-2 rounded-xl px-4 text-[14px] font-semibold"
            style={{
              backgroundColor:
                recordingState === 'recording' ? 'var(--dv-danger)' : 'var(--dv-accent)',
              color: recordingState === 'recording' ? '#ffffff' : 'var(--dv-accent-ink)',
            }}
          >
            <span>
              {recordingState === 'recording'
                ? '点击结束'
                : recordingState === 'settling'
                  ? '处理中'
                  : '按此说话'}
            </span>
          </button>
        </section>
      )}

      {/* Search + On-demand Export */}
      <section className="flex flex-col gap-2">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            onSearchSubmit(searchQuery);
          }}
          className="flex flex-wrap items-center gap-2"
        >
          <label id={searchLabelId} htmlFor="dv-search-input" className="sr-only">
            搜索历史语音
          </label>
          <input
            id="dv-search-input"
            type="search"
            value={searchQuery}
            data-user-dirty={searchDirty ? 'true' : undefined}
            onChange={(e) => {
              setSearchDirty(true);
              onSearchQueryChange(e.target.value);
            }}
            onKeyDown={handleSearchKeyDown}
            onCompositionEnd={() => {
              lastCompositionEndRef.current = performance.now();
            }}
            placeholder="搜索说过的关键词"
            className="dv-input min-h-[38px] min-w-[160px] flex-1 px-3 text-[13px]"
          />
          <button
            type="submit"
            className="dv-subtle-btn min-h-[38px] min-w-[52px] rounded-lg px-3 text-[13px] font-medium"
          >
            搜索
          </button>
          <button
            type="button"
            aria-expanded={exportOpen}
            onClick={() => setExportOpen((prev) => !prev)}
            className="dv-ghost-btn min-h-[38px] min-w-[52px] rounded-lg px-2.5 text-[13px] font-medium"
          >
            导出
          </button>
        </form>

        {exportOpen && (
          <div className="flex flex-wrap items-center gap-2 pt-0.5 text-[12px]">
            <span style={{ color: 'var(--dv-ink-muted)' }}>近 30 天记录：</span>
            {(['md', 'jsonl', 'csv'] as const).map((fmt) => (
              <button
                key={fmt}
                type="button"
                onClick={() => onExport(fmt)}
                className="dv-subtle-btn min-h-[36px] min-w-[44px] rounded-lg px-2.5 text-[12px] font-medium"
              >
                {fmt === 'md' ? 'Markdown' : fmt.toUpperCase()}
              </button>
            ))}
          </div>
        )}
      </section>

      {/* Borderless day-grouped timeline */}
      <div
        ref={listRef}
        onScroll={handleListScroll}
        aria-label="语音记录列表"
        className="ux-scroll-fade-y flex-1 space-y-5 overflow-y-auto pb-4"
      >
        {loadingHistory && (
          <div className="space-y-3 py-2" aria-label="加载中">
            <div className="ux-skeleton h-12 w-full" data-motion="wave" />
            <div className="ux-skeleton h-12 w-5/6" data-motion="wave" />
          </div>
        )}

        {!loadingHistory && utterances.length === 0 && (
          <div className="py-10 text-center text-[13px]" style={{ color: 'var(--dv-ink-subtle)' }}>
            暂无匹配的语音记录
          </div>
        )}

        {!loadingHistory &&
          grouped.map(([day, items]) => (
            <section key={day} className="space-y-1">
              <h2
                className="pb-1 text-[12px] font-medium"
                style={{ color: 'var(--dv-ink-subtle)' }}
              >
                {day}
              </h2>
              <div>
                {items.map((u) => (
                  <article key={u.id} className="dv-divider py-3">
                    <div className="mb-1 flex flex-wrap items-center justify-between gap-2 text-[12px]">
                      <div
                        className="flex flex-wrap items-center gap-x-2"
                        style={{ color: 'var(--dv-ink-subtle)' }}
                      >
                        <span className="ux-tabular">{formatFriendlyClock(u.t_start)}</span>
                        <span className="ux-tabular">{formatFriendlyDuration(u.duration_ms)}</span>
                        {u.style_mode && <span>{STYLE_LABELS[u.style_mode]}</span>}
                      </div>

                      <div className="flex items-center gap-1">
                        {u.audio.tier !== 'none' && !audioUrls[u.id] && (
                          <button
                            type="button"
                            disabled={loadingAudioId === u.id}
                            onClick={() => onPlayAudio(u.id)}
                            className="dv-ghost-btn min-h-[36px] min-w-[44px] rounded-md px-2 text-[12px]"
                          >
                            {loadingAudioId === u.id ? '加载中' : '原声'}
                          </button>
                        )}
                        <button
                          type="button"
                          onClick={() => onCopyText(u.clean_text, u.id)}
                          className="dv-ghost-btn min-h-[36px] min-w-[44px] rounded-md px-2 text-[12px]"
                        >
                          {copiedId === u.id ? '已复制' : '复制'}
                        </button>
                      </div>
                    </div>

                    <p className="whitespace-pre-wrap break-words text-[14px] leading-relaxed">
                      {u.clean_text}
                    </p>

                    {u.verbatim_raw && u.verbatim_raw !== u.clean_text && (
                      <details className="mt-1.5 text-[12px]" style={{ color: 'var(--dv-ink-muted)' }}>
                        <summary className="inline-flex min-h-[36px] cursor-pointer select-none items-center">
                          查看原话对比
                        </summary>
                        <p className="pb-1 pt-0.5 whitespace-pre-wrap break-words">
                          {u.verbatim_raw}
                        </p>
                      </details>
                    )}

                    {audioUrls[u.id] && (
                      <audio
                        controls
                        autoPlay
                        src={audioUrls[u.id]}
                        className="mt-2 h-8 w-full"
                      />
                    )}
                  </article>
                ))}
              </div>
            </section>
          ))}
      </div>
    </div>
  );
}
