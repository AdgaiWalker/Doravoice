import type { ReactNode } from 'react';

export type MainTab = 'records' | 'ai' | 'prefs';

export interface MainShellProps {
  activeTab: MainTab;
  onSelectTab: (tab: MainTab) => void;
  recordingState: 'idle' | 'recording' | 'settling';
  onPrimaryAction: () => void;
  notice?: string;
  onDismissNotice?: () => void;
  children: ReactNode;
}

const TAB_ITEMS: Array<[MainTab, string]> = [
  ['records', '记录'],
  ['ai', 'AI 连接'],
  ['prefs', '偏好'],
];

export function MainShell({
  activeTab,
  onSelectTab,
  recordingState,
  onPrimaryAction,
  notice,
  onDismissNotice,
  children,
}: MainShellProps) {
  const isRecording = recordingState === 'recording';
  const isSettling = recordingState === 'settling';

  return (
    <div className="dv-stage-shell">
      <div className="dv-main-surface mx-auto flex min-h-[100dvh] w-full max-w-2xl flex-col px-4 pb-10 pt-3">
        <header className="dv-divider flex flex-wrap items-center justify-between gap-2 pb-3">
          <div className="flex items-center gap-3">
            <span className="text-[15px] font-semibold tracking-tight">DoraVoice</span>
            <nav aria-label="主导航" role="tablist" className="flex items-center gap-1">
              {TAB_ITEMS.map(([key, label]) => (
                <button
                  key={key}
                  type="button"
                  role="tab"
                  aria-selected={activeTab === key}
                  onClick={() => onSelectTab(key)}
                  className="dv-tab-btn min-h-[36px] min-w-[44px] rounded-lg px-2.5 text-[13px] font-medium"
                >
                  {label}
                </button>
              ))}
            </nav>
          </div>

          <button
            id="dv-primary-action"
            type="button"
            onClick={onPrimaryAction}
            className="ux-btn-squish inline-flex min-h-[36px] min-w-[44px] items-center justify-center gap-2 rounded-full px-3.5 text-[13px] font-medium"
            style={{
              backgroundColor: isRecording ? 'var(--dv-danger)' : 'var(--dv-accent)',
              color: isRecording ? '#ffffff' : 'var(--dv-accent-ink)',
            }}
          >
            <span
              className={`inline-block h-2 w-2 rounded-full ${
                isRecording ? 'dv-dot-pulse' : ''
              }`}
              style={{
                backgroundColor: isRecording ? '#ffffff' : 'var(--dv-accent-ink)',
              }}
              aria-hidden="true"
            />
            <span>
              {isRecording ? '停止' : isSettling ? '上屏中' : '开始说话'}
            </span>
          </button>
        </header>

        {notice && (
          <div
            role="status"
            className="dv-divider flex items-center justify-between gap-2 py-2.5 text-[12px]"
            style={{ color: 'var(--dv-ink-muted)' }}
          >
            <span className="min-w-0 truncate">{notice}</span>
            {onDismissNotice && (
              <button
                type="button"
                onClick={onDismissNotice}
                className="dv-ghost-btn min-h-[36px] min-w-[36px] shrink-0 rounded-md px-2 text-[12px]"
              >
                关闭
              </button>
            )}
          </div>
        )}

        <main className="flex flex-1 flex-col pt-4">{children}</main>
      </div>
    </div>
  );
}
