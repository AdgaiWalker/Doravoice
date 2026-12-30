import { useState } from 'react';
import type { StatsLedger } from '../types/doravoice.ts';
import { formatFriendlyDuration } from '../utils/jargonGuard.ts';

export interface SkillTargetSummary {
  display_name: string;
  action: string;
}

export interface AiConnectViewProps {
  inTauri: boolean;
  skillReady: boolean;
  skillTargets: SkillTargetSummary[];
  syncingSkills: boolean;
  onSyncSkills: () => void;
  stats: StatsLedger | null;
  onOpenDataFolder: () => void;
  onCopyPrompt: (text: string) => void;
}

const AHA_PROMPT_TEXT =
  '我刚才用 DoraVoice 说了什么？请帮我读取最近一条记录并简要总结要点。注意：严禁向我索要或发送任何密码、私钥或 API Key 明文。';

export function AiConnectView({
  inTauri,
  skillReady,
  skillTargets,
  syncingSkills,
  onSyncSkills,
  stats,
  onOpenDataFolder,
  onCopyPrompt,
}: AiConnectViewProps) {
  const [copied, setCopied] = useState(false);

  const connected = skillTargets.filter((t) =>
    ['created', 'updated', 'up_to_date'].includes(t.action),
  );

  const handleCopy = () => {
    onCopyPrompt(AHA_PROMPT_TEXT);
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1800);
  };

  return (
    <div className="flex flex-col gap-6">
      <section className="dv-divider pb-5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="text-[14px] font-semibold">已自动连接的 AI 助手</h2>
            <p className="mt-1 text-[12px]" style={{ color: 'var(--dv-ink-muted)' }}>
              {skillReady
                ? connected.length > 0
                  ? `已就绪 ${connected.length} 个助手，可以直接向它们提问你刚才说过的话`
                  : '暂未检测到可接入的 AI 助手目录'
                : '正在检测本机 AI 助手'}
            </p>
          </div>
          <button
            type="button"
            onClick={onSyncSkills}
            disabled={syncingSkills}
            className="dv-subtle-btn min-h-[36px] min-w-[68px] rounded-lg px-3 text-[12px] font-medium disabled:opacity-50"
          >
            {syncingSkills ? '同步中' : '重新同步'}
          </button>
        </div>

        {connected.length > 0 && (
          <ul className="mt-3 grid grid-cols-1 gap-2 sm:grid-cols-2">
            {connected.map((item) => (
              <li
                key={item.display_name}
                className="flex items-center gap-2 py-1 text-[13px]"
              >
                <span
                  className="inline-block h-2 w-2 shrink-0 rounded-full"
                  style={{ backgroundColor: 'var(--dv-accent)' }}
                  aria-hidden="true"
                />
                <span className="truncate">{item.display_name}</span>
              </li>
            ))}
          </ul>
        )}
      </section>

      <section className="dv-divider pb-5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="text-[14px] font-semibold">问问你的 AI</h2>
          <button
            id="dv-ai-copy-prompt"
            type="button"
            onClick={handleCopy}
            className="dv-subtle-btn min-h-[36px] min-w-[72px] rounded-lg px-3 text-[12px] font-medium"
          >
            {copied ? '已复制' : '复制这句话'}
          </button>
        </div>
        <p
          id="dv-ai-aha-prompt"
          className="mt-2 rounded-lg p-3 text-[13px] leading-relaxed"
          style={{ backgroundColor: 'var(--dv-surface-tint)', color: 'var(--dv-ink)' }}
        >
          {AHA_PROMPT_TEXT}
        </p>
      </section>

      <section className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h2 className="text-[14px] font-semibold">我的原声档案</h2>
          <p className="mt-1 text-[12px]" style={{ color: 'var(--dv-ink-muted)' }}>
            累计保存{' '}
            <span className="ux-tabular font-medium">
              {stats?.lifetime.utterances ?? 0}
            </span>{' '}
            条 ·{' '}
            <span className="ux-tabular font-medium">
              {formatFriendlyDuration(stats?.lifetime.duration_ms ?? 0)}
            </span>
          </p>
        </div>

        {inTauri && (
          <button
            type="button"
            onClick={onOpenDataFolder}
            className="dv-subtle-btn min-h-[36px] min-w-[96px] rounded-lg px-3 text-[12px] font-medium"
          >
            在访达中打开
          </button>
        )}
      </section>
    </div>
  );
}
