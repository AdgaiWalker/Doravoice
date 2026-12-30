import type {
  AsrProvider,
  AsrStreamSession,
  CredentialStore,
  LexiconEntry,
} from '../types/index.ts';
import {
  DEFAULT_DASHSCOPE_MODEL,
  DEFAULT_DASHSCOPE_WS_URL,
  DashScopeAsrProvider,
} from './dashscopeProvider.ts';
import { Qwen3MlxAsrProvider } from './qwen3MlxProvider.ts';
import { SherpaAsrProvider } from './sherpaProvider.ts';

export type SwitchableAsrMode =
  | 'auto'
  | 'online'
  | 'sensevoice'
  | 'qwen3_local'
  | 'dashscope_qwen31';

export interface SwitchableAsrStatus {
  active_mode: SwitchableAsrMode;
  active_model: string;
  qwen3_local_available: boolean;
  qwen3_local_ready: boolean;
  dashscope_configured: boolean;
  dashscope_model: string;
  dashscope_ws_url: string;
  dashscope_last_error: string | null;
}

export class SwitchableAsrProvider implements AsrProvider {
  readonly name = 'switchable-asr';
  private mode: SwitchableAsrMode;
  private readonly sherpa: SherpaAsrProvider;
  private readonly qwen3Local: Qwen3MlxAsrProvider;
  private readonly dashscope: DashScopeAsrProvider;

  constructor(opts: {
    initialMode: SwitchableAsrMode;
    credentialStore: CredentialStore;
    dashscopeModel?: string;
    dashscopeWsUrl?: string;
    sherpaProvider?: SherpaAsrProvider;
  }) {
    this.mode = opts.initialMode;
    this.sherpa =
      opts.sherpaProvider ??
      new SherpaAsrProvider({
        mode: opts.initialMode === 'sensevoice' ? 'sensevoice' : 'online',
      });
    this.qwen3Local = new Qwen3MlxAsrProvider({
      previewProvider: this.sherpa,
    });
    this.dashscope = new DashScopeAsrProvider({
      credentialStore: opts.credentialStore,
      model: opts.dashscopeModel || DEFAULT_DASHSCOPE_MODEL,
      wsUrl: opts.dashscopeWsUrl || DEFAULT_DASHSCOPE_WS_URL,
      fallbackProvider: this.qwen3Local.isAvailable() ? this.qwen3Local : this.sherpa,
    });
  }

  getActiveMode(): SwitchableAsrMode {
    return this.mode;
  }

  private getActiveProvider(): AsrProvider {
    switch (this.mode) {
      case 'qwen3_local':
        return this.qwen3Local;
      case 'dashscope_qwen31':
        return this.dashscope;
      default:
        return this.sherpa;
    }
  }

  getModelId(): string {
    return this.getActiveProvider().getModelId?.() ?? this.getActiveProvider().name;
  }

  isReady(): boolean {
    if (this.mode === 'dashscope_qwen31') {
      return this.dashscope.isReady() || this.sherpa.isReady();
    }
    if (this.mode === 'qwen3_local') {
      return this.qwen3Local.isReady() || this.sherpa.isReady();
    }
    return this.sherpa.isReady();
  }

  async init(): Promise<void> {
    await this.sherpa.init();
    await this.dashscope.hasApiKey();
    if (this.mode === 'qwen3_local' && this.qwen3Local.isAvailable()) {
      // Warm MLX worker without crashing server startup if download/init is slow
      void this.qwen3Local.init().catch(() => {});
    }
  }

  async switchMode(nextMode: SwitchableAsrMode): Promise<SwitchableAsrStatus> {
    this.mode = nextMode;
    if (nextMode === 'qwen3_local' && this.qwen3Local.isAvailable()) {
      void this.qwen3Local.init().catch(() => {});
    }
    if (nextMode === 'dashscope_qwen31') {
      await this.dashscope.hasApiKey();
    }
    return this.getStatus();
  }

  updateDashScopeConfig(opts: { model?: string; wsUrl?: string }): void {
    if (opts.model !== undefined) {
      this.dashscope.setModel(opts.model);
    }
    if (opts.wsUrl !== undefined) {
      this.dashscope.setWsUrl(opts.wsUrl);
    }
  }

  async getStatus(): Promise<SwitchableAsrStatus> {
    const dashConfigured = await this.dashscope.hasApiKey();
    return {
      active_mode: this.mode,
      active_model: this.getModelId(),
      qwen3_local_available: this.qwen3Local.isAvailable(),
      qwen3_local_ready: this.qwen3Local.isWorkerReady(),
      dashscope_configured: dashConfigured,
      dashscope_model: this.dashscope.getModelId(),
      dashscope_ws_url: this.dashscope.getWsUrl(),
      dashscope_last_error: this.dashscope.getLastError(),
    };
  }

  async transcribeWithMode(
    mode: SwitchableAsrMode,
    pcm16: Int16Array,
    hotwords?: LexiconEntry[],
  ): Promise<{ text: string; modelId: string }> {
    if (mode === 'qwen3_local') {
      const text = await this.qwen3Local.transcribeOffline(pcm16, hotwords);
      return { text, modelId: this.qwen3Local.getModelId() };
    }
    if (mode === 'dashscope_qwen31') {
      const text = await this.dashscope.transcribeOffline(pcm16, hotwords);
      return { text, modelId: this.dashscope.getModelId() };
    }
    if (mode === 'sensevoice') {
      const sv = new SherpaAsrProvider({ mode: 'sensevoice' });
      try {
        await sv.init();
        const text = await sv.transcribeOffline(pcm16, hotwords);
        return { text, modelId: sv.getModelId() };
      } finally {
        await sv.dispose();
      }
    }
    const text = await this.sherpa.transcribeOffline(pcm16, hotwords);
    return { text, modelId: this.sherpa.getModelId() };
  }

  createSession(hotwords?: LexiconEntry[]): AsrStreamSession {
    return this.getActiveProvider().createSession(hotwords);
  }

  transcribeOffline(pcm16: Int16Array, hotwords?: LexiconEntry[]): Promise<string> {
    return this.getActiveProvider().transcribeOffline(pcm16, hotwords);
  }

  async dispose(): Promise<void> {
    await Promise.all([
      this.qwen3Local.dispose(),
      this.dashscope.dispose(),
      this.sherpa.dispose(),
    ]);
  }
}
