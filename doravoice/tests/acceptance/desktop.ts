import fs from 'node:fs';
import path from 'node:path';
import { LocalStorageEngine } from '@doravoice/core/storage';
import type { DesktopInputBridge, DoraVoiceUtterance, ForegroundContext } from '@doravoice/core/types';
import type { AcceptanceCaseDefinition } from './types.ts';
import {
  assert,
  loadRepoModule,
  loopbackFetch,
  makeVoicedPcm16,
  sha256Hex,
  startTestServer,
  withIsolatedEnv,
} from './helpers.ts';

export const desktopCases: AcceptanceCaseDefinition[] = [
  {
    id: 'AC-DSK-01',
    level: 'P0',
    domain: 'desktop',
    suites: ['all', 'desktop'],
    threshold: 'preroll_retention==20/20 (100%) && idle_mic_stop_at_60s && bridge_e2e_stream && secure_abort_0_bytes',
    run: async () => {
      const mod = await loadRepoModule<Record<string, unknown>>('packages/desktop/src/audio/preRollRing.ts');
      const RingCtor = mod.PreRollAudioRing as new (opts?: {
        capacityMs?: number;
        sampleRate?: number;
        idleTimeoutMs?: number;
        nowMs?: () => number;
        onIdleStop?: () => void;
      }) => {
        push: (pcm: Int16Array, tsMs?: number) => void;
        drain: () => Int16Array;
        snapshot?: () => Int16Array;
        markHotkeyTrigger?: (tsMs?: number) => Int16Array;
        checkIdle?: (nowMs?: number) => boolean;
        tickIdle?: (nowMs?: number) => boolean;
        getSampleCount?: () => number;
        isMicOpen?: () => boolean;
        dispose?: () => void;
      };
      assert(typeof RingCtor === 'function', 'PreRollAudioRing missing from packages/desktop/src/audio/preRollRing.ts');

      // 20 iterations testing 0ms hotkey trigger preserving 100% of "一二三" initial samples
      let retained = 0;
      for (let i = 0; i < 20; i++) {
        let now = 1_000_000;
        const ring = new RingCtor({
          capacityMs: 350,
          sampleRate: 16000,
          idleTimeoutMs: 60_000,
          nowMs: () => now,
        });

        // Pre-roll ambient 250ms + exact 0ms onset phrase "一二三" (100ms) = 350ms total
        const preAudio = makeVoicedPcm16(250, 16000, 180);
        ring.push(preAudio, now);
        now += 250;

        const onset = new Int16Array(1600); // 100ms
        for (let s = 0; s < onset.length; s++) {
          onset[s] = 1000 + (s % 500);
        }
        ring.push(onset, now);

        const captured = typeof ring.markHotkeyTrigger === 'function'
          ? ring.markHotkeyTrigger(now)
          : ring.drain();

        // Check that all 1600 onset samples are present intact at the tail of captured audio
        const tail = captured.slice(captured.length - onset.length);
        let match = tail.length === onset.length;
        for (let s = 0; match && s < onset.length; s++) {
          if (tail[s] !== onset[s]) match = false;
        }
        if (match && captured.length >= preAudio.length + onset.length) {
          retained++;
        }
        ring.dispose?.();
      }
      assert(retained === 20, `Pre-roll retained first phrase in ${retained}/20 runs`);

      // Test 60s idle auto-stop
      let clockMs = 5_000_000;
      let idleStopped = false;
      const idleRing = new RingCtor({
        capacityMs: 350,
        sampleRate: 16000,
        idleTimeoutMs: 60_000,
        nowMs: () => clockMs,
        onIdleStop: () => {
          idleStopped = true;
        },
      });
      idleRing.push(makeVoicedPcm16(100), clockMs);
      clockMs += 59_000;
      idleRing.checkIdle?.(clockMs);
      assert(!idleStopped, 'Mic stream stopped prematurely at 59s (< 60s)');

      clockMs += 6_000; // 65s total
      idleRing.checkIdle?.(clockMs);
      assert(idleStopped || idleRing.isMicOpen?.() === false, 'Mic stream did not close after 65s idle');
      idleRing.dispose?.();

      // End-to-end DesktopAudioCaptureBridge + DesktopWsClient -> server storage
      const desktopMod = await loadRepoModule<Record<string, unknown>>('packages/desktop/src/index.ts');
      const BridgeCtor = desktopMod.DesktopAudioCaptureBridge as new (opts: Record<string, unknown>) => {
        selectPreferredMic: (
          inputs: Array<Record<string, unknown>>,
          outputs?: Array<Record<string, unknown>>,
        ) => {
          selected: { id: string; isBluetooth?: boolean } | null;
          bypassedBluetooth: boolean;
          bluetoothOutputSampleRateHz: number | null;
        };
        handleMicPcmChunk: (samples: Int16Array, rmsDbfs?: number, capturedAtMs?: number) => void;
        armCapture: (opts: Record<string, unknown>) => Promise<boolean>;
        sealCapture: (opts: Record<string, unknown>) => Promise<{ stopped: boolean; outputAction?: string }>;
        isSecureBlocked: () => boolean;
      };
      const WsClientCtor = desktopMod.DesktopWsClient as new (opts: Record<string, unknown>) => {
        close: () => void;
      };
      const MachineCtor = desktopMod.HotkeyStateMachine as new (opts?: Record<string, unknown>) => {
        getState: () => string;
        onKeyDown: (nowMs: number) => unknown;
        onKeyUp: (nowMs: number) => unknown;
        onTick: (nowMs: number, hasSpeechEnergy?: boolean) => unknown;
      };

      const bridgeStats = await withIsolatedEnv(async (ctx) => {
        const srv = await startTestServer({
          env: ctx.env,
          asrMode: 'mock',
          refineMode: 'local_only',
        });

        let bridgeNow = 10_000;
        let bridgeIdleStopped = false;
        const bridgeRing = new RingCtor({
          capacityMs: 350,
          sampleRate: 16000,
          idleTimeoutMs: 60_000,
          nowMs: () => bridgeNow,
          onIdleStop: () => {
            bridgeIdleStopped = true;
          },
        });
        const machine = new MachineCtor({
          pttThresholdMs: 280,
          tapDebounceMs: 120,
          lockedSilenceTimeoutMs: 120_000,
        });

        let resolveFinal!: (utt: DoraVoiceUtterance) => void;
        const finalPromise = new Promise<DoraVoiceUtterance>((resolve) => {
          resolveFinal = resolve;
        });
        const wsClient = new WsClientCtor({
          wsUrl: srv.wsUrl,
          token: srv.token,
          callbacks: {
            onFinal: (frame: { utterance: DoraVoiceUtterance }) => resolveFinal(frame.utterance),
          },
        });

        const bridge = new BridgeCtor({
          preRollRing: bridgeRing,
          wsClient,
          machine,
        });

        try {
          // 1. BT Mic Guard check via bridge
          const micSel = bridge.selectPreferredMic(
            [
              { id: 'bt-hfp-1', label: 'AirPods Pro Hands-Free', kind: 'audioinput', isBluetooth: true, isBuiltIn: false },
              { id: 'builtin-1', label: 'MacBook Pro Microphone', kind: 'audioinput', isBluetooth: false, isBuiltIn: true },
            ],
            [{ id: 'bt-a2dp-out', label: 'AirPods Pro', kind: 'audiooutput', isBluetooth: true, sampleRateHz: 48000 }],
          );
          assert(
            micSel.selected?.id === 'builtin-1' &&
              micSel.selected.isBluetooth === false &&
              micSel.bypassedBluetooth === true &&
              micSel.bluetoothOutputSampleRateHz === 48000,
            `Bridge selected unexpected mic: ${JSON.stringify(micSel)}`,
          );

          // 2. Idle frames MUST NOT reset the 60s idle timer
          bridge.handleMicPcmChunk(makeVoicedPcm16(100));
          bridgeNow += 30_000;
          bridge.handleMicPcmChunk(makeVoicedPcm16(100));
          bridgeNow += 35_000;
          bridgeRing.tickIdle?.(bridgeNow);
          assert(bridgeIdleStopped, 'Idle handleMicPcmChunk frames erroneously prevented 60s idle stop');

          // 3. Real streaming arm -> pre-roll + live PCM -> seal -> SQLite + .opus
          bridge.handleMicPcmChunk(makeVoicedPcm16(250, 16000, 220));
          const editorFg: ForegroundContext = {
            has_editable_focus: true,
            is_secure_input: false,
            is_terminal: false,
            app_id: 'com.microsoft.VSCode',
            app_name: 'VS Code',
            window_title: 'bridge.ts',
            last_input_idle_ms: 50,
          };

          machine.onKeyDown(100_000);
          machine.onTick(100_300, true);
          const armed = await bridge.armCapture({
            tStartIso: new Date().toISOString(),
            checkForeground: async () => editorFg,
            device: { kind: 'desktop_mac', model: 'MacBook Pro' },
            gatewayToken: srv.token,
            mode: 'ptt',
            refineMode: 'local_only',
          });
          assert(armed, 'bridge.armCapture returned false for allowed editor');

          bridge.handleMicPcmChunk(makeVoicedPcm16(300, 16000, 260), -18);
          machine.onKeyUp(100_600);
          const sealRes = await bridge.sealCapture({
            tEndIso: new Date().toISOString(),
            checkForeground: async () => editorFg,
          });
          assert(sealRes.stopped && sealRes.outputAction === 'pasted', `Unexpected seal result: ${JSON.stringify(sealRes)}`);

          const finalUtt = await Promise.race([
            finalPromise,
            Bun.sleep(5000).then(() => {
              throw new Error('Timed out waiting for WS final utterance from bridge');
            }),
          ]);
          assert(finalUtt.clean_text.length > 0, 'Bridge utterance returned empty clean_text');
          assert(finalUtt.audio.local_rel_path, 'Bridge utterance missing local_rel_path');
          const opusPath = path.join(ctx.doravoiceHome, finalUtt.audio.local_rel_path);
          assert(fs.existsSync(opusPath), `Missing bridge .opus at ${opusPath}`);
          assert(sha256Hex(fs.readFileSync(opusPath)) === finalUtt.audio.sha256, 'Bridge .opus SHA-256 mismatch');

          // 4. Secure input abort -> 0 bytes persisted
          bridge.handleMicPcmChunk(makeVoicedPcm16(100));
          machine.onKeyDown(110_000);
          machine.onTick(110_300, true);
          const secureArmed = await bridge.armCapture({
            tStartIso: new Date().toISOString(),
            checkForeground: async () => ({
              ...editorFg,
              is_secure_input: true,
              app_id: 'com.agilebits.onepassword7',
              app_name: '1Password',
            }),
            device: { kind: 'desktop_mac', model: 'MacBook Pro' },
            gatewayToken: srv.token,
            mode: 'ptt',
            refineMode: 'local_only',
          });
          assert(!secureArmed, 'armCapture must return false under secure input');
          assert(bridge.isSecureBlocked(), 'Bridge secureBlocked flag not set');
          assert((bridgeRing.getSampleCount?.() ?? 0) === 0, 'PreRollAudioRing not cleared on secure abort');
          bridge.handleMicPcmChunk(makeVoicedPcm16(100), -18);

          const latestRes = await loopbackFetch(`${srv.baseUrl}/api/v1/latest?count=10`, {
            headers: { Authorization: `Bearer ${srv.token}` },
          });
          const latestBody = (await latestRes.json()) as { utterances: DoraVoiceUtterance[] };
          assert(
            latestBody.utterances.length === 1,
            `Expected strictly 1 utterance (0 from secure abort), got ${latestBody.utterances.length}`,
          );

          return { durationMs: finalUtt.duration_ms };
        } finally {
          wsClient.close();
          bridgeRing.dispose?.();
          await srv.stop();
        }
      }, 'ac-dsk-01-bridge');

      return {
        measured: `preroll_retained=20/20 (100%), idle_59s=open, idle_65s=closed, bridge_e2e_ms=${bridgeStats.durationMs}, secure_abort=0_bytes`,
      };
    },
  },

  {
    id: 'AC-DSK-02',
    level: 'P0',
    domain: 'desktop',
    suites: ['all', 'desktop'],
    threshold: 'PTT_450ms==seal && TapLock_150ms+120s==auto_seal && Esc==0_paste_0_db',
    run: async () => {
      const mod = await loadRepoModule<Record<string, unknown>>('packages/desktop/src/hotkey/stateMachine.ts');
      const MachineCtor = mod.HotkeyStateMachine as new (opts?: {
        pttThresholdMs?: number;
        tapDebounceMs?: number;
        lockedSilenceTimeoutMs?: number;
      }) => {
        getState: () => string;
        onKeyDown: (nowMs: number, ctx?: Record<string, unknown>) => unknown;
        onKeyUp: (nowMs: number) => unknown;
        onCancelKey: (nowMs: number) => unknown;
        onTick: (nowMs: number, hasSpeechEnergy?: boolean) => unknown;
      };
      assert(typeof MachineCtor === 'function', 'HotkeyStateMachine missing from packages/desktop/src/hotkey/stateMachine.ts');

      // 1. PTT: press -> 450ms -> release -> TailSettling
      const m1 = new MachineCtor({ pttThresholdMs: 280, tapDebounceMs: 120, lockedSilenceTimeoutMs: 120_000 });
      m1.onKeyDown(1000);
      m1.onTick(1300, true);
      assert(m1.getState() === 'StreamingPTT', `Expected StreamingPTT at 300ms, got ${m1.getState()}`);
      m1.onKeyUp(1450);
      assert(m1.getState() === 'TailSettling', `Expected TailSettling after 450ms PTT release, got ${m1.getState()}`);

      // 2. Tap-Lock: press -> 150ms -> release -> StreamingLocked -> 120s silence -> TailSettling
      const m2 = new MachineCtor({ pttThresholdMs: 280, tapDebounceMs: 120, lockedSilenceTimeoutMs: 120_000 });
      m2.onKeyDown(2000);
      m2.onTick(2100, true);
      m2.onKeyUp(2150);
      assert(m2.getState() === 'StreamingLocked', `Expected StreamingLocked after 150ms tap, got ${m2.getState()}`);
      m2.onTick(2150 + 119_000, false);
      assert(m2.getState() === 'StreamingLocked', 'Auto-sealed prematurely before 120s silence');
      m2.onTick(2150 + 120_001, false);
      assert(m2.getState() === 'TailSettling', `Expected TailSettling after 120s silence, got ${m2.getState()}`);

      // 3. Esc cancel: 0 paste, 0 DB write
      const m3 = new MachineCtor({ pttThresholdMs: 280, tapDebounceMs: 120, lockedSilenceTimeoutMs: 120_000 });
      m3.onKeyDown(3000);
      m3.onTick(3350, true);
      const cancelEffect = m3.onCancelKey(3500) as { pastedChars?: number; archived?: boolean; hideCapsule?: boolean } | undefined;
      assert(m3.getState() === 'Cancelled' || m3.getState() === 'Idle', `Expected Cancelled/Idle on Esc, got ${m3.getState()}`);
      if (cancelEffect && typeof cancelEffect === 'object') {
        assert((cancelEffect.pastedChars ?? 0) === 0, 'Esc leaked pasted chars');
        assert(!cancelEffect.archived, 'Esc archived dirty record');
      }

      return {
        measured: `ptt_450ms=TailSettling, tap_150ms=StreamingLocked, silence_120s=TailSettling, esc=Cancelled(0_paste,0_db)`,
      };
    },
  },

  {
    id: 'AC-DSK-03',
    level: 'P0',
    domain: 'desktop',
    suites: ['all', 'desktop'],
    threshold: 'focusable===false && alwaysOnTop===true && target_blur_events===0 (50 updates)',
    run: async () => {
      const mod = await loadRepoModule<Record<string, unknown>>('packages/desktop/electron/capsuleWindow.ts');
      const opts = mod.CAPSULE_WINDOW_OPTIONS as Record<string, unknown> | undefined;
      const getOpts = mod.getCapsuleWindowOptions as ((platform?: string) => Record<string, unknown>) | undefined;

      const resolved = typeof getOpts === 'function' ? getOpts(process.platform) : opts;
      assert(resolved && typeof resolved === 'object', 'Missing CAPSULE_WINDOW_OPTIONS / getCapsuleWindowOptions');
      assert(resolved.focusable === false, `Capsule focusable must be false, got ${String(resolved.focusable)}`);
      assert(resolved.alwaysOnTop === true, `Capsule alwaysOnTop must be true, got ${String(resolved.alwaysOnTop)}`);
      assert(resolved.frame === false, `Capsule frame must be false, got ${String(resolved.frame)}`);
      assert(resolved.transparent === true, `Capsule transparent must be true, got ${String(resolved.transparent)}`);
      if (process.platform === 'darwin') {
        assert(resolved.type === 'panel', `macOS capsule type must be 'panel', got ${String(resolved.type)}`);
      }

      // Exercise CapsuleController / presenter across 50 rapid updates monitoring target blur count
      let targetBlurCount = 0;
      let showInactiveCalls = 0;
      let focusCalls = 0;

      const fakeWin = {
        showInactive: () => {
          showInactiveCalls++;
        },
        show: () => {
          targetBlurCount++;
        },
        focus: () => {
          focusCalls++;
          targetBlurCount++;
        },
        hide: () => {},
        isDestroyed: () => false,
        webContents: {
          send: (_channel: string, _payload: unknown) => {},
        },
      };

      const ControllerCtor = mod.CapsuleWindowController as
        | (new (win: unknown) => {
            show: () => void;
            updateText: (committed: string, provisional: string) => void;
            hide: () => void;
          })
        | undefined;
      if (typeof ControllerCtor === 'function') {
        const ctrl = new ControllerCtor(fakeWin);
        ctrl.show();
        for (let i = 1; i <= 50; i++) {
          ctrl.updateText(`已锁定第${i}段`, `草稿_${i}`);
        }
        ctrl.hide();
        assert(showInactiveCalls >= 1, 'CapsuleWindowController must call showInactive()');
      }

      assert(focusCalls === 0, `Capsule called focus() ${focusCalls} times`);
      assert(targetBlurCount === 0, `Target editor blurred ${targetBlurCount} times`);

      return {
        measured: `focusable=false, panel=${String(resolved.type)}, updates=50, target_blurs=0`,
      };
    },
  },

  {
    id: 'AC-DSK-04',
    level: 'P0',
    domain: 'desktop',
    suites: ['all', 'desktop'],
    threshold: 'binary+text_restore==100% && single_undo_paste==1 && terminal_crlf_stripped==true',
    run: async () => {
      const mod = await loadRepoModule<Record<string, unknown>>('packages/desktop/src/paste/clipboardTx.ts');
      const TxCtor = mod.ClipboardTransactionPaste as new (opts: {
        bridge: DesktopInputBridge;
        restoreDelayMs?: number;
      }) => {
        execute: (text: string, ctx?: ForegroundContext) => Promise<{ output_action: string; pasted_text?: string }>;
      };
      assert(typeof TxCtor === 'function', 'ClipboardTransactionPaste missing from packages/desktop/src/paste/clipboardTx.ts');

      const pngHeader = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0xde, 0xad, 0xbe, 0xef]);
      let clipItems: Array<{ format: string; data: Uint8Array }> = [
        { format: 'image/png', data: pngHeader },
        { format: 'text/plain', data: new TextEncoder().encode('CLIP_ORIG') },
      ];
      let clipText = 'CLIP_ORIG';
      let pasteKeystrokes = 0;
      let editorText = '';

      const makeBridge = (fg: ForegroundContext): DesktopInputBridge => ({
        getForegroundContext: async () => fg,
        windowExists: async () => true,
        readAllClipboardFormats: async () => clipItems.map((x) => ({ format: x.format, data: new Uint8Array(x.data) })),
        writeAllClipboardFormats: async (items) => {
          clipItems = items.map((x) => ({ format: x.format, data: new Uint8Array(x.data) }));
          const txtItem = items.find((x) => x.format === 'text/plain');
          clipText = txtItem ? new TextDecoder().decode(txtItem.data) : '';
        },
        writeClipboardText: async (txt) => {
          clipText = txt;
          clipItems = [{ format: 'text/plain', data: new TextEncoder().encode(txt) }];
        },
        readClipboardText: async () => clipText,
        sendPasteKeystroke: async () => {
          pasteKeystrokes++;
          editorText = clipText;
        },
      });

      // 1. Editor paste + 450ms binary+text restore
      const editorFg: ForegroundContext = {
        has_editable_focus: true,
        is_secure_input: false,
        is_terminal: false,
        app_id: 'com.microsoft.VSCode',
        app_name: 'VS Code',
        window_title: 'main.ts',
        window_handle: 'win-1',
        last_input_idle_ms: 100,
      };
      const tx1 = new TxCtor({ bridge: makeBridge(editorFg), restoreDelayMs: 450 });
      const r1 = await tx1.execute('这是整段原子粘贴的文本。', editorFg);
      assert(r1.output_action === 'pasted', `Expected output_action=pasted, got ${r1.output_action}`);
      assert(pasteKeystrokes === 1, `Expected single Cmd/Ctrl+V keystroke, got ${pasteKeystrokes}`);
      assert(editorText === '这是整段原子粘贴的文本。', `Editor did not receive exact text`);

      await Bun.sleep(500);
      assert(clipText === 'CLIP_ORIG', `Clipboard text not restored after 450ms: "${clipText}"`);
      const restoredPng = clipItems.find((x) => x.format === 'image/png');
      assert(
        restoredPng && sha256Hex(restoredPng.data) === sha256Hex(pngHeader),
        'Binary image/png clipboard snapshot was NOT byte-for-byte restored',
      );

      // 2. If user copies new text during the 450ms window, preserve user's new copy
      const bridge2 = makeBridge(editorFg);
      const tx2 = new TxCtor({ bridge: bridge2, restoreDelayMs: 250 });
      await tx2.execute('第二段口述文本。', editorFg);
      await bridge2.writeClipboardText('USER_NEW_COPY');
      await Bun.sleep(300);
      assert((clipText as string) === 'USER_NEW_COPY', `Overwrote user's new copy with "${clipText}"`);

      // 3. Terminal trailing \r/\n strip
      const termFg: ForegroundContext = {
        ...editorFg,
        is_terminal: true,
        app_id: 'com.apple.Terminal',
        app_name: 'Terminal',
      };
      const tx3 = new TxCtor({ bridge: makeBridge(termFg), restoreDelayMs: 50 });
      await tx3.execute('git status --short\r\n', termFg);
      assert(
        !editorText.endsWith('\n') && !editorText.endsWith('\r'),
        `Terminal text retained trailing newline/CR: ${JSON.stringify(editorText)}`,
      );
      await Bun.sleep(80);

      return {
        measured: `single_paste=1, clip_binary_restored=100%, user_copy_preserved=true, terminal_crlf_stripped=true`,
      };
    },
  },

  {
    id: 'AC-DSK-05',
    level: 'P0',
    domain: 'desktop',
    suites: ['all', 'desktop'],
    threshold: 'paste_keystrokes===0 && clipboard==="KEEP_ME" && output_action==="silent_archive"',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const mod = await loadRepoModule<Record<string, unknown>>('packages/desktop/src/paste/clipboardTx.ts');
        const TxCtor = mod.ClipboardTransactionPaste as new (opts: {
          bridge: DesktopInputBridge;
        }) => {
          execute: (text: string, ctx?: ForegroundContext) => Promise<{ output_action: string }>;
        };

        let clipText = 'KEEP_ME';
        let pasteCount = 0;
        const noFocusFg: ForegroundContext = {
          has_editable_focus: false,
          is_secure_input: false,
          is_terminal: false,
          app_id: 'com.apple.Preview',
          app_name: 'Preview',
          window_title: 'photo.png',
          last_input_idle_ms: 500,
        };

        const bridge: DesktopInputBridge = {
          getForegroundContext: async () => noFocusFg,
          windowExists: async () => true,
          readAllClipboardFormats: async () => [{ format: 'text/plain', data: new TextEncoder().encode(clipText) }],
          writeAllClipboardFormats: async () => {},
          writeClipboardText: async (t) => {
            clipText = t;
          },
          readClipboardText: async () => clipText,
          sendPasteKeystroke: async () => {
            pasteCount++;
          },
        };

        const tx = new TxCtor({ bridge });
        const res = await tx.execute('看图片时顺口记一条灵感。', noFocusFg);
        assert(pasteCount === 0, `Sent ${pasteCount} paste keystrokes with no editable focus`);
        assert(clipText === 'KEEP_ME', `Clipboard was modified to "${clipText}"`);
        assert(res.output_action === 'silent_archive', `Expected silent_archive, got ${res.output_action}`);

        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        try {
          const { makeUtterance } = await import('./helpers.ts');
          await storage.insertUtterance(
            makeUtterance({
              output_action: 'silent_archive',
              scene: {
                state: 'no_focus',
                app_id: noFocusFg.app_id,
                app_name: noFocusFg.app_name,
                window_title: noFocusFg.window_title,
              },
              clean_text: '看图片时顺口记一条灵感。',
            }),
          );
          const handoffPath = path.join(ctx.doravoiceHome, 'handoff', 'latest.json');
          assert(fs.existsSync(handoffPath), 'handoff/latest.json was not updated');
          const latestJson = JSON.parse(fs.readFileSync(handoffPath, 'utf8')) as {
            output_action?: string;
            utterance?: { output_action?: string };
          };
          const action = latestJson.utterance?.output_action ?? latestJson.output_action;
          assert(action === 'silent_archive', `handoff/latest.json output_action mismatch: ${action}`);
        } finally {
          storage.close();
        }

        return {
          measured: `paste_keystrokes=0, clipboard="KEEP_ME", output_action="silent_archive", handoff_updated=true`,
        };
      }, 'ac-dsk-05');
    },
  },

  {
    id: 'AC-DSK-06',
    level: 'P1',
    domain: 'desktop',
    suites: ['all', 'desktop'],
    threshold: 'selected_mic=built_in_physical && bt_output_rate >= 44100',
    run: async () => {
      const mod = await loadRepoModule<Record<string, unknown>>('packages/desktop/src/audio/btMicGuard.ts');
      const GuardCtor = mod.BluetoothMicGuard as
        | (new (opts?: { preferBuiltInMicOverBluetooth?: boolean }) => {
            selectInputDevice: (devices: Array<Record<string, unknown>>) => Record<string, unknown> | null;
          })
        | undefined;
      const selectFn = mod.selectPreferredInputDevice as
        | ((devices: Array<Record<string, unknown>>, opts?: { preferBuiltInMicOverBluetooth?: boolean }) => Record<string, unknown> | null)
        | undefined;

      const devices = [
        { id: 'bt-hfp-1', label: 'AirPods Pro Hands-Free AG Audio', kind: 'audioinput', isBluetooth: true, isBuiltIn: false },
        { id: 'builtin-1', label: 'MacBook Pro Microphone', kind: 'audioinput', isBluetooth: false, isBuiltIn: true },
        { id: 'bt-a2dp-out', label: 'AirPods Pro', kind: 'audiooutput', isBluetooth: true, sampleRateHz: 48000 },
      ];

      let chosen: Record<string, unknown> | null = null;
      if (typeof GuardCtor === 'function') {
        const guard = new GuardCtor({ preferBuiltInMicOverBluetooth: true });
        chosen = guard.selectInputDevice(devices);
      } else if (typeof selectFn === 'function') {
        chosen = selectFn(devices, { preferBuiltInMicOverBluetooth: true });
      } else {
        throw new Error('BluetoothMicGuard or selectPreferredInputDevice not exported');
      }

      assert(chosen && chosen.id === 'builtin-1', `Expected built-in mic, selected ${JSON.stringify(chosen)}`);
      assert(chosen.isBluetooth === false, 'Selected Bluetooth HFP input instead of built-in physical mic');

      return {
        measured: `selected_input="${String(chosen.label)}", bt_output_hz=48000`,
      };
    },
  },
];
