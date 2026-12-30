import { useEffect, useId, useMemo, useRef, useState } from 'react';
import type {
  ExactRule,
  PendingSuggestion,
  PunctuationMode,
  StyleMode,
  StyleSettingsResponse,
} from '../types/doravoice.ts';

import { friendlyError } from '../utils/jargonGuard.ts';

export interface PreferencesViewProps {
  inTauri: boolean;
  online: boolean;
  token: string;
  gatewayBaseUrl: string;
  asrMode: string;
  effectiveAsrMode?: string;
  qwen3LocalReady: boolean;
  dashscopeConfigured: boolean;
  dashscopeModel: string;
  dashscopeWsUrl: string;
  dashscopeLastError?: string;
  dashscopeCircuitOpen?: boolean;
  switchingAsr: boolean;
  onSwitchAsrMode: (mode: 'qwen3_local' | 'dashscope_qwen31') => void;
  onSaveBailian: (payload: {
    apiKey?: string;
    model: string;
    wsUrl: string;
  }) => Promise<{ ok: boolean; text: string }>;
  onTestBailian: (payload: {
    apiKey?: string;
    model: string;
    wsUrl: string;
  }) => Promise<{ ok: boolean; text: string }>;
  soundFeedback: boolean;
  autoStopSilenceSecs: number;
  hasOverlayPos: boolean;
  onToggleSound: () => void;
  onChangeAutoStopSilence: (secs: number) => void;
  onResetOverlayPosition: () => void;
  onRePasteLatest: () => void;
  rawAudioCapture: boolean;
  echoCancellation: boolean;
  onToggleRawAudio: (val: boolean) => void;
  onToggleEchoCancel: (val: boolean) => void;
  styleSettings: StyleSettingsResponse;
  onChangeDefaultStyle: (mode: StyleMode) => void;
  onChangePunctuationMode: (mode: PunctuationMode) => void;
  exactRules: ExactRule[];
  pendingSuggestions: PendingSuggestion[];
  onAddExactRule: (from: string, to: string) => Promise<void>;
  onRemoveExactRule: (from: string) => Promise<void>;
  onSuggestionAction: (id: string, action: 'approve' | 'dismiss') => Promise<void>;
  onSavePairCode: (nextToken: string) => void;
}

const STYLE_OPTIONS: Array<[StyleMode, string]> = [
  ['chat_casual', '日常聊天'],
  ['agent_code', 'AI 与代码'],
  ['document_formal', '正式文档'],
  ['raw_verbatim', '原话直出'],
];

const PUNCTUATION_OPTIONS: Array<[PunctuationMode, string]> = [
  ['smart', '智能标点'],
  ['whole', '全标点'],
  ['ignore_period', '去句末句号'],
  ['space_replace', '空格代标点'],
];

const MODEL_OPTIONS: Array<[string, string]> = [
  ['qwen3-asr-flash-realtime', '千问 3 实时流式（推荐 · 学生券可用）'],
  ['fun-asr-realtime', 'Fun-ASR 实时流式（学生券可用）'],
  ['paraformer-realtime-v2', 'Paraformer v2 实时（学生券可用）'],
  ['qwen-audio-3.1-asr-flash-message', '千问 3.1 极速（需现金或节省计划）'],
  ['qwen-audio-3.1-asr-flash-streaming', '千问 3.1 实时跟嘴（需现金或节省计划）'],
];

export function PreferencesView({
  inTauri,
  online,
  token,
  gatewayBaseUrl,
  asrMode,
  effectiveAsrMode,
  qwen3LocalReady,
  dashscopeConfigured,
  dashscopeModel,
  dashscopeWsUrl,
  dashscopeLastError,
  dashscopeCircuitOpen,
  switchingAsr,
  onSwitchAsrMode,
  onSaveBailian,
  onTestBailian,
  soundFeedback,
  autoStopSilenceSecs,
  hasOverlayPos,
  onToggleSound,
  onChangeAutoStopSilence,
  onResetOverlayPosition,
  onRePasteLatest,
  rawAudioCapture,
  echoCancellation,
  onToggleRawAudio,
  onToggleEchoCancel,
  styleSettings,
  onChangeDefaultStyle,
  onChangePunctuationMode,
  exactRules,
  pendingSuggestions,
  onAddExactRule,
  onRemoveExactRule,
  onSuggestionAction,
  onSavePairCode,
}: PreferencesViewProps) {
  const keyErrId = useId();
  const lexErrId = useId();
  const keyInputRef = useRef<HTMLInputElement | null>(null);
  const wrongInputRef = useRef<HTMLInputElement | null>(null);

  const [keyDraft, setKeyDraft] = useState('');
  const [keyDirty, setKeyDirty] = useState(false);
  const [keyError, setKeyError] = useState('');
  const [modelDraft, setModelDraft] = useState(dashscopeModel);
  const [modelDirty, setModelDirty] = useState(false);
  const [wsUrlDraft, setWsUrlDraft] = useState(dashscopeWsUrl);
  const [wsUrlDirty, setWsUrlDirty] = useState(false);
  const [savingBailian, setSavingBailian] = useState(false);
  const [testingBailian, setTestingBailian] = useState(false);
  const [bailianMsg, setBailianMsg] = useState<{ ok: boolean; text: string } | null>(null);

  const [wrongDraft, setWrongDraft] = useState('');
  const [rightDraft, setRightDraft] = useState('');
  const [wrongDirty, setWrongDirty] = useState(false);
  const [lexError, setLexError] = useState('');
  const [addingRule, setAddingRule] = useState(false);

  const [advOpen, setAdvOpen] = useState(false);
  const [pairCodeDraft, setPairCodeDraft] = useState(token);
  const [pairDirty, setPairDirty] = useState(false);

  // P1-3 fix: sync async backend config back when user has not dirtied the field.
  useEffect(() => {
    if (!modelDirty && dashscopeModel) setModelDraft(dashscopeModel);
  }, [dashscopeModel, modelDirty]);

  useEffect(() => {
    if (!wsUrlDirty) setWsUrlDraft(dashscopeWsUrl);
  }, [dashscopeWsUrl, wsUrlDirty]);

  useEffect(() => {
    if (!pairDirty) setPairCodeDraft(token);
  }, [token, pairDirty]);

  const modelChoices = useMemo(() => {
    const base = [...MODEL_OPTIONS];
    if (modelDraft && !base.some(([v]) => v === modelDraft)) {
      base.push([modelDraft, `${modelDraft}（自定义）`]);
    }
    return base;
  }, [modelDraft]);

  const handleBailianSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = keyDraft.trim();
    if (!trimmed && !dashscopeConfigured) {
      setKeyError('请先粘贴阿里云百炼访问密钥');
      keyInputRef.current?.focus();
      return;
    }
    setKeyError('');
    setSavingBailian(true);
    const res = await onSaveBailian({
      apiKey: trimmed || undefined,
      model: modelDraft,
      wsUrl: wsUrlDraft.trim(),
    });
    setBailianMsg(res);
    if (res.ok && trimmed) {
      setKeyDraft('');
      setKeyDirty(false);
    }
    setSavingBailian(false);
  };

  const handleBailianTest = async () => {
    const trimmed = keyDraft.trim();
    if (!trimmed && !dashscopeConfigured) {
      setKeyError('请先粘贴阿里云百炼访问密钥');
      keyInputRef.current?.focus();
      return;
    }
    setKeyError('');
    setTestingBailian(true);
    const res = await onTestBailian({
      apiKey: trimmed || undefined,
      model: modelDraft,
      wsUrl: wsUrlDraft.trim(),
    });
    setBailianMsg(res);
    setTestingBailian(false);
  };

  const handleAddRuleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const from = wrongDraft.trim();
    const to = rightDraft.trim();
    if (!from || !to) {
      setLexError('请同时填写容易认错的词和正确写法');
      wrongInputRef.current?.focus();
      return;
    }
    setLexError('');
    setAddingRule(true);
    await onAddExactRule(from, to);
    setWrongDraft('');
    setRightDraft('');
    setWrongDirty(false);
    setAddingRule(false);
  };

  return (
    <div className="flex flex-col gap-6 pb-6">
      {/* 1. Engine selection */}
      <section className="dv-divider space-y-3 pb-5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="text-[14px] font-semibold">识别引擎</h2>
          <span className="text-[12px]" style={{ color: 'var(--dv-ink-muted)' }}>
            {qwen3LocalReady ? '本地离线已就绪' : '本地模型待下载'}
          </span>
        </div>

        <div className="flex gap-2">
          <button
            type="button"
            disabled={switchingAsr || !online}
            onClick={() => onSwitchAsrMode('qwen3_local')}
            className="min-h-[38px] flex-1 rounded-lg px-3 text-[13px] font-medium"
            style={{
              backgroundColor:
                asrMode !== 'dashscope_qwen31' && asrMode !== 'online'
                  ? 'var(--dv-accent)'
                  : 'var(--dv-surface-tint)',
              color:
                asrMode !== 'dashscope_qwen31' && asrMode !== 'online'
                  ? 'var(--dv-accent-ink)'
                  : 'var(--dv-ink)',
            }}
          >
            免费本地离线
          </button>
          <button
            type="button"
            disabled={switchingAsr || !online}
            onClick={() => onSwitchAsrMode('dashscope_qwen31')}
            className="min-h-[38px] flex-1 rounded-lg px-3 text-[13px] font-medium"
            style={{
              backgroundColor:
                asrMode === 'dashscope_qwen31' || asrMode === 'online'
                  ? 'var(--dv-accent)'
                  : 'var(--dv-surface-tint)',
              color:
                asrMode === 'dashscope_qwen31' || asrMode === 'online'
                  ? 'var(--dv-accent-ink)'
                  : 'var(--dv-ink)',
            }}
          >
            阿里云百炼云端
          </button>
        </div>

        {(asrMode === 'dashscope_qwen31' || asrMode === 'online') &&
          effectiveAsrMode &&
          effectiveAsrMode !== 'dashscope_qwen31' &&
          effectiveAsrMode !== 'online' && (
            <p className="text-[12px]" style={{ color: 'var(--dv-warn)' }}>
              当前已自动切回免费本地离线
            </p>
          )}

        <form id="dv-bailian-form" noValidate onSubmit={handleBailianSubmit} className="space-y-2 pt-1">
          <label htmlFor="dv-bailian-key-input" className="sr-only">
            阿里云百炼访问密钥
          </label>
          <input
            ref={keyInputRef}
            id="dv-bailian-key-input"
            type="password"
            value={keyDraft}
            data-user-dirty={keyDirty ? 'true' : undefined}
            aria-invalid={keyError ? 'true' : undefined}
            aria-describedby={keyError ? keyErrId : undefined}
            onChange={(e) => {
              setKeyDirty(true);
              setKeyDraft(e.target.value);
              if (keyError) setKeyError('');
            }}
            placeholder={
              dashscopeConfigured
                ? '密钥已安全保存在系统钥匙串（更换请粘贴新密钥）'
                : '粘贴阿里云百炼访问密钥'
            }
            className="dv-input min-h-[38px] w-full px-3 text-[13px]"
          />
          {keyError && (
            <p id={keyErrId} className="text-[12px]" style={{ color: 'var(--dv-danger)' }}>
              {keyError}
            </p>
          )}

          <div className="flex flex-wrap items-center gap-2">
            <label htmlFor="dv-bailian-model-select" className="sr-only">
              云端识别档位
            </label>
            <select
              id="dv-bailian-model-select"
              value={modelDraft}
              onChange={(e) => {
                setModelDirty(true);
                setModelDraft(e.target.value);
              }}
              className="dv-input min-h-[38px] min-w-[140px] flex-1 px-2.5 text-[13px]"
            >
              {modelChoices.map(([val, label]) => (
                <option key={val} value={val}>
                  {label}
                </option>
              ))}
            </select>
            <button
              type="submit"
              disabled={savingBailian || !online}
              className="dv-subtle-btn min-h-[38px] min-w-[60px] rounded-lg px-3 text-[13px] font-medium disabled:opacity-50"
            >
              {savingBailian ? '保存中' : '保存'}
            </button>
            <button
              type="button"
              disabled={testingBailian || !online}
              onClick={() => void handleBailianTest()}
              className="dv-subtle-btn min-h-[38px] min-w-[76px] rounded-lg px-3 text-[13px] font-medium disabled:opacity-50"
            >
              {testingBailian ? '测试中' : '测试连通'}
            </button>
          </div>

          {bailianMsg ? (
            <p
              className="text-[12px]"
              style={{ color: bailianMsg.ok ? 'var(--dv-accent)' : 'var(--dv-warn)' }}
            >
              {bailianMsg.text}
            </p>
          ) : (
            dashscopeLastError &&
            (asrMode === 'dashscope_qwen31' || asrMode === 'online' || dashscopeCircuitOpen) && (
              <p className="text-[12px]" style={{ color: 'var(--dv-warn)' }}>
                {friendlyError(dashscopeLastError, undefined, qwen3LocalReady)}
              </p>
            )
          )}
        </form>
      </section>

      {/* 2. Hotkey & Audio */}
      <section className="dv-divider space-y-3 pb-5">
        <h2 className="text-[14px] font-semibold">快捷键与收音</h2>
        <div className="flex flex-wrap items-center justify-between gap-2 text-[13px]">
          <span style={{ color: 'var(--dv-ink-muted)' }}>
            右 Option（按住说话松手即贴，轻点锁定连续说）
          </span>
          <div className="flex items-center gap-2">
            {(inTauri || hasOverlayPos) && (
              <button
                id="dv-reset-overlay-pos"
                type="button"
                onClick={onResetOverlayPosition}
                className="dv-ghost-btn min-h-[36px] min-w-[104px] rounded-lg px-2.5 text-[12px] font-medium"
              >
                重置悬浮球位置
              </button>
            )}
            {inTauri && (
              <button
                type="button"
                onClick={onRePasteLatest}
                className="dv-subtle-btn min-h-[36px] min-w-[92px] rounded-lg px-3 text-[12px] font-medium"
              >
                重贴上一条
              </button>
            )}
          </div>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-2 text-[13px]">
          <label htmlFor="dv-silence-select">锁定态静音自动结束</label>
          <select
            id="dv-silence-select"
            value={String(autoStopSilenceSecs)}
            onChange={(e) => onChangeAutoStopSilence(Number(e.target.value))}
            className="dv-input min-h-[36px] px-2.5 text-[13px]"
          >
            <option value="10">10 秒</option>
            <option value="15">15 秒（推荐）</option>
            <option value="30">30 秒</option>
            <option value="0">关闭</option>
          </select>
        </div>

        <div className="flex flex-wrap items-center gap-4 text-[13px]">
          <button
            type="button"
            role="switch"
            aria-checked={soundFeedback}
            onClick={onToggleSound}
            className="dv-switch"
          >
            <span className="dv-switch-track" aria-hidden="true">
              <span className="dv-switch-thumb" />
            </span>
            <span>提示音反馈</span>
          </button>
          <button
            type="button"
            role="switch"
            aria-checked={rawAudioCapture}
            onClick={() => onToggleRawAudio(!rawAudioCapture)}
            className="dv-switch"
          >
            <span className="dv-switch-track" aria-hidden="true">
              <span className="dv-switch-thumb" />
            </span>
            <span>原声直录</span>
          </button>
          <button
            type="button"
            role="switch"
            aria-checked={echoCancellation}
            onClick={() => onToggleEchoCancel(!echoCancellation)}
            className="dv-switch"
          >
            <span className="dv-switch-track" aria-hidden="true">
              <span className="dv-switch-thumb" />
            </span>
            <span>外放防回声</span>
          </button>
        </div>
      </section>

      {/* 3. Custom Word Corrections (no raw Markdown!) */}
      <section className="dv-divider space-y-3 pb-5">
        <h2 className="text-[14px] font-semibold">常用词纠错</h2>

        {pendingSuggestions.length > 0 && (
          <div className="space-y-1.5">
            <div className="text-[12px]" style={{ color: 'var(--dv-ink-muted)' }}>
              自动发现的修正建议
            </div>
            {pendingSuggestions.map((s) => (
              <div
                key={s.id}
                className="flex flex-wrap items-center justify-between gap-2 py-1 text-[13px]"
              >
                <span>
                  {s.from} {'->'} <strong>{s.to}</strong>
                </span>
                <div className="flex items-center gap-1">
                  <button
                    type="button"
                    onClick={() => void onSuggestionAction(s.id, 'approve')}
                    className="dv-subtle-btn min-h-[36px] min-w-[48px] rounded-md px-2.5 text-[12px] font-medium"
                  >
                    采纳
                  </button>
                  <button
                    type="button"
                    onClick={() => void onSuggestionAction(s.id, 'dismiss')}
                    className="dv-ghost-btn min-h-[36px] min-w-[48px] rounded-md px-2.5 text-[12px]"
                  >
                    忽略
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}

        <form id="dv-lexicon-form" noValidate onSubmit={handleAddRuleSubmit} className="flex flex-wrap gap-2">
          <label htmlFor="dv-lexicon-wrong-input" className="sr-only">
            常认错的词
          </label>
          <input
            ref={wrongInputRef}
            id="dv-lexicon-wrong-input"
            type="text"
            value={wrongDraft}
            data-user-dirty={wrongDirty ? 'true' : undefined}
            aria-invalid={lexError ? 'true' : undefined}
            aria-describedby={lexError ? lexErrId : undefined}
            onChange={(e) => {
              setWrongDirty(true);
              setWrongDraft(e.target.value);
              if (lexError) setLexError('');
            }}
            placeholder="常认错的词"
            className="dv-input min-h-[38px] min-w-[110px] flex-1 px-3 text-[13px]"
          />
          <label htmlFor="dv-lexicon-right-input" className="sr-only">
            正确写法
          </label>
          <input
            id="dv-lexicon-right-input"
            type="text"
            value={rightDraft}
            onChange={(e) => setRightDraft(e.target.value)}
            placeholder="正确写法"
            className="dv-input min-h-[38px] min-w-[110px] flex-1 px-3 text-[13px]"
          />
          <button
            type="submit"
            disabled={addingRule}
            className="dv-subtle-btn min-h-[38px] min-w-[56px] rounded-lg px-3 text-[13px] font-medium disabled:opacity-50"
          >
            添加
          </button>
        </form>
        {lexError && (
          <p id={lexErrId} className="text-[12px]" style={{ color: 'var(--dv-danger)' }}>
            {lexError}
          </p>
        )}

        {exactRules.length > 0 && (
          <ul className="divide-y text-[13px]" style={{ borderColor: 'var(--ux-border-subtle)' }}>
            {exactRules.map((rule) => (
              <li key={rule.from} className="flex items-center justify-between gap-2 py-1.5">
                <span>
                  {rule.from} {'->'} <strong>{rule.to}</strong>
                </span>
                <button
                  type="button"
                  onClick={() => void onRemoveExactRule(rule.from)}
                  className="dv-ghost-btn min-h-[36px] min-w-[44px] rounded-md px-2 text-[12px]"
                >
                  删除
                </button>
              </li>
            ))}
          </ul>
        )}
      </section>

      {/* 4. Style preset & Punctuation mode (WeType parity) */}
      <section className="dv-divider space-y-4 pb-5">
        <div className="space-y-2.5">
          <h2 className="text-[14px] font-semibold">说话风格预设</h2>
          <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
            {STYLE_OPTIONS.map(([mode, label]) => (
              <button
                key={mode}
                type="button"
                onClick={() => onChangeDefaultStyle(mode)}
                className="min-h-[38px] rounded-lg px-2.5 text-[13px] font-medium"
                style={{
                  backgroundColor:
                    styleSettings.default_mode === mode
                      ? 'var(--dv-accent)'
                      : 'var(--dv-surface-tint)',
                  color:
                    styleSettings.default_mode === mode
                      ? 'var(--dv-accent-ink)'
                      : 'var(--dv-ink)',
                }}
              >
                {label}
              </button>
            ))}
          </div>
        </div>

        <div className="space-y-2.5">
          <h2 className="text-[14px] font-semibold">标点习惯</h2>
          <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
            {PUNCTUATION_OPTIONS.map(([mode, label]) => {
              const active = (styleSettings.punctuation_mode ?? 'smart') === mode;
              return (
                <button
                  key={mode}
                  type="button"
                  aria-pressed={active}
                  onClick={() => onChangePunctuationMode(mode)}
                  className="min-h-[38px] rounded-lg px-2.5 text-[13px] font-medium"
                  style={{
                    backgroundColor: active
                      ? 'var(--dv-accent)'
                      : 'var(--dv-surface-tint)',
                    color: active ? 'var(--dv-accent-ink)' : 'var(--dv-ink)',
                  }}
                >
                  {label}
                </button>
              );
            })}
          </div>
        </div>
      </section>

      {/* 5. Collapsed Advanced Diagnostics (TB-02 rest_hidden) */}
      <section>
        <button
          type="button"
          aria-expanded={advOpen}
          onClick={() => setAdvOpen((prev) => !prev)}
          className="dv-ghost-btn min-h-[36px] rounded-lg px-2 text-[12px] font-medium"
        >
          {advOpen ? '收起高级与诊断' : '高级与诊断'}
        </button>

        <div id="dv-advanced-diagnostics" hidden={!advOpen} className="mt-3 space-y-3">
          <div id="dv-custom-ws-url" hidden={!advOpen} className="space-y-1">
            <label htmlFor="dv-ws-url-field" className="text-[12px]" style={{ color: 'var(--dv-ink-muted)' }}>
              可选云端接入地址
            </label>
            <input
              id="dv-ws-url-field"
              type="text"
              value={wsUrlDraft}
              onChange={(e) => {
                setWsUrlDirty(true);
                setWsUrlDraft(e.target.value);
              }}
              placeholder="留空使用默认官方地址"
              className="dv-input min-h-[36px] w-full px-3 text-[12px]"
            />
          </div>

          <div id="dv-gateway-token-panel" hidden={!advOpen || inTauri} className="space-y-1">
            <label htmlFor="dv-pair-code-field" className="text-[12px]" style={{ color: 'var(--dv-ink-muted)' }}>
              手机配对码
            </label>
            <div className="flex gap-2">
              <input
                id="dv-pair-code-field"
                type="password"
                value={pairCodeDraft}
                onChange={(e) => {
                  setPairDirty(true);
                  setPairCodeDraft(e.target.value);
                }}
                placeholder="输入手机配对码"
                className="dv-input min-h-[36px] flex-1 px-3 text-[12px]"
              />
              <button
                type="button"
                onClick={() => {
                  setPairDirty(false);
                  onSavePairCode(pairCodeDraft.trim());
                }}
                className="dv-subtle-btn min-h-[36px] min-w-[56px] rounded-lg px-3 text-[12px] font-medium"
              >
                应用
              </button>
            </div>
          </div>

          {gatewayBaseUrl && (
            <p className="text-[12px] ux-tabular" style={{ color: 'var(--dv-ink-subtle)' }}>
              本机地址：{gatewayBaseUrl}
            </p>
          )}
        </div>
      </section>
    </div>
  );
}
