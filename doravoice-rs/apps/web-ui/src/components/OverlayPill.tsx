import { useEffect, useRef, useState } from 'react';
import type { OverlayStatePayload } from '../types/doravoice.ts';
import {
  getRuntimeStatus,
  isTauriRuntime,
  startOverlayDrag,
  subscribeOverlayState,
} from '../bridge/runtimeBridge.ts';

const BAR_WEIGHTS = [0.42, 0.78, 1.0, 0.72, 0.38];

function readDemoOverlayState(): OverlayStatePayload | null {
  if (typeof window === 'undefined' || isTauriRuntime()) return null;
  const demo = new URLSearchParams(window.location.search).get('demo');
  if (demo === 'recording') {
    return {
      recording_state: 'recording',
      engine_label: '云端',
      style_mode: 'chat_casual',
      recording_mode: 'hold',
      level_norm: 0.68,
    };
  }
  if (demo === 'streaming') {
    return {
      recording_state: 'recording',
      engine_label: '云端',
      style_mode: 'agent_code',
      recording_mode: 'locked',
      level_norm: 0.52,
      live_text: '帮我把这段语音存成高清原声',
    };
  }
  if (demo === 'off_focus') {
    return {
      recording_state: 'idle',
      engine_label: '云端',
      style_mode: 'chat_casual',
      off_focus_text: '明天下午三点开评审会',
      hint: '已复制 · Command+V 粘贴',
    };
  }
  return null;
}

export function OverlayPill() {
  const [overlay, setOverlay] = useState<OverlayStatePayload>(
    () =>
      readDemoOverlayState() ?? {
        recording_state: 'idle',
        engine_label: '本地',
        style_mode: 'agent_code',
        level_norm: 0.16,
      },
  );
  const [copiedFallback, setCopiedFallback] = useState(false);
  const receivedEventRef = useRef(false);

  useEffect(() => {
    document.documentElement.dataset.view = 'overlay';

    let unlisten = () => {};
    let disposed = false;

    void subscribeOverlayState((next) => {
      if (!disposed) {
        receivedEventRef.current = true;
        setOverlay(next);
      }
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });

    if (isTauriRuntime()) {
      void getRuntimeStatus()
        .then((status) => {
          if (disposed || receivedEventRef.current) return;
          const isCloud =
            status.asr_mode === 'dashscope_qwen31' || status.asr_mode === 'online';
          setOverlay((prev) => ({
            ...prev,
            recording_state: status.recording_state,
            engine_label: isCloud ? '云端' : '本地',
            style_mode: status.style_mode,
            degraded_cpu: status.cpu_only,
          }));
        })
        .catch(() => undefined);
    }

    return () => {
      disposed = true;
      unlisten();
    };
  }, []);

  const isRecording = overlay.recording_state === 'recording';
  const isSettling = overlay.recording_state === 'settling';
  const isLocked = overlay.recording_mode === 'locked';
  const liveText = overlay.live_text?.trim() ?? '';
  const hintText = overlay.hint?.trim() ?? '';
  const offFocusText = overlay.off_focus_text?.trim() ?? '';
  const isFallbackToast = Boolean(offFocusText) || hintText.includes('剪贴板');
  const countdown =
    typeof overlay.auto_stop_countdown_secs === 'number' &&
    overlay.auto_stop_countdown_secs > 0
      ? overlay.auto_stop_countdown_secs
      : null;

  const displayTail =
    liveText.length > 26 ? `...${liveText.slice(-26)}` : liveText;
  const fallbackTail =
    offFocusText.length > 24 ? `...${offFocusText.slice(-24)}` : offFocusText;
  const level = Math.max(0.12, Math.min(1, overlay.level_norm ?? 0.22));

  const bubbleVisible =
    isFallbackToast ||
    countdown !== null ||
    isSettling ||
    Boolean(displayTail) ||
    (isRecording && isLocked);

  const orbState = isFallbackToast
    ? 'fallback'
    : isSettling
      ? 'settling'
      : isRecording
        ? 'recording'
        : 'idle';

  const handleDragStart = (e: React.MouseEvent<HTMLDivElement>) => {
    if (e.button !== 0 || e.detail !== 1 || !isTauriRuntime()) return;
    const target = e.target as HTMLElement | null;
    if (target?.closest('[data-no-drag="true"]')) return;
    e.preventDefault();
    void startOverlayDrag().catch(() => undefined);
  };

  const handleCopyFallback = async () => {
    const text = offFocusText || liveText;
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      setCopiedFallback(true);
      window.setTimeout(() => setCopiedFallback(false), 1500);
    } catch {
      // ignore
    }
  };

  return (
    <div
      onMouseDown={handleDragStart}
      className="flex h-screen w-screen select-none items-center justify-start gap-2.5 overflow-hidden bg-transparent px-2.5"
      aria-live="polite"
    >
      {/* Compact 52x52 emerald green draggable floating orb */}
      <div className="dv-orb-shell">
        {isRecording && !isFallbackToast && (
          <span className="dv-orb-ripple" aria-hidden="true" />
        )}
        {isLocked && isRecording && (
          <span className="dv-orb-lock-dot" aria-label="已锁定连续说" />
        )}
        <div
          className="dv-orb-btn"
          data-state={orbState}
          data-locked={isLocked ? 'true' : 'false'}
          role="status"
          aria-label={isRecording ? '正在聆听，可拖动位置' : 'DoraVoice 悬浮球，可拖动位置'}
        >
          {isRecording && !isFallbackToast ? (
            <div className="flex h-[20px] items-center gap-[3px]" aria-hidden="true">
              {BAR_WEIGHTS.map((weight, idx) => {
                const scale = Math.max(0.26, Math.min(1, 0.24 + level * 0.76 * weight));
                return (
                  <span
                    key={idx}
                    className="dv-wave-bar"
                    style={{ transform: `scaleY(${scale.toFixed(3)})` }}
                  />
                );
              })}
            </div>
          ) : (
            <svg
              width="22"
              height="22"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2.1"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <rect x="9" y="3" width="6" height="11" rx="3" />
              <path d="M5 11a7 7 0 0 0 14 0" />
              <path d="M12 18v3" />
            </svg>
          )}
        </div>
      </div>

      {/* Expandable frosted side bubble appears for text/countdown/fallback/locked */}
      {bubbleVisible && (
        <div className="dv-orb-bubble flex min-w-0 items-center gap-2">
          <div className="min-w-0 flex-1">
            <div className="truncate text-[13px] font-medium leading-snug">
              {fallbackTail
                ? fallbackTail
                : countdown !== null
                  ? `即将自动结束（${countdown}秒）`
                  : isSettling
                    ? '正在上屏'
                    : displayTail || (isLocked ? '正在聆听' : hintText)}
            </div>
            {(isFallbackToast || (isRecording && (displayTail || isLocked))) && (
              <div
                className="truncate text-[11px] leading-tight"
                style={{ color: 'var(--dv-pill-muted)' }}
              >
                {isFallbackToast
                  ? '已复制 · Command+V 粘贴'
                  : `${isLocked ? '已锁定 · ' : ''}${overlay.engine_label}实时`}
              </div>
            )}
          </div>

          {isFallbackToast && offFocusText && (
            <button
              type="button"
              data-no-drag="true"
              onClick={() => void handleCopyFallback()}
              className="dv-subtle-btn shrink-0 rounded-md px-2 py-1 text-[11px] font-medium"
            >
              {copiedFallback ? '已复制' : '复制'}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
