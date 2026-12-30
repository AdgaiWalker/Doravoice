export {
  IDLE_MIC_TIMEOUT_MS,
  PRE_ROLL_CAPACITY_SAMPLES,
  PRE_ROLL_DURATION_MS,
  PRE_ROLL_SAMPLE_RATE,
  PreRollAudioRing,
  type PreRollAudioRingOptions,
} from './audio/preRollRing.ts';
export {
  BluetoothMicGuard,
  selectPreferredInputDevice,
  type AudioDeviceKind,
  type AudioInputDeviceInfo,
  type AudioOutputDeviceInfo,
  type BluetoothMicGuardOptions,
  type BluetoothMicSelectionResult,
} from './audio/btMicGuard.ts';
export {
  computePcm16RmsDbfs,
  DEFAULT_SPEECH_ACTIVITY_THRESHOLD_DBFS,
  DesktopAudioCaptureBridge,
  type ArmCaptureOptions,
  type DesktopAudioCaptureBridgeOptions,
  type SealCaptureOptions,
  type SealCaptureResult,
} from './audio/captureBridge.ts';
export {
  HotkeyStateMachine,
  type HotkeyMachineCallbacks,
  type HotkeySealReason,
  type HotkeyState,
  type HotkeyStateMachineOptions,
} from './hotkey/stateMachine.ts';
export {
  DEFAULT_ESCAPE_KEYCODE,
  DEFAULT_TRIGGER_KEYCODE,
  UiohookHotkeyAdapter,
  type UiohookAdapterOptions,
  type UiohookEmitterLike,
  type UiohookKeyEventLike,
} from './hotkey/uiohookAdapter.ts';
export {
  BackspaceWatch,
  ClipboardTransactionPaste,
  type BackspaceWatchOptions,
  type ClipboardTransactionConstructorOptions,
  type ClipboardTransactionOutcome,
  type ClipboardTransactionParams,
  type ClipboardTransactionResult,
} from './paste/clipboardTx.ts';
export {
  DesktopWsClient,
  type DesktopWsCallbacks,
  type DesktopWsClientOptions,
} from './ws/desktopWsClient.ts';
export {
  CAPSULE_WINDOW_OPTIONS,
  CapsuleWindowController,
  NonFocusableCapsuleController,
  buildCapsuleWindowOptions,
  createCapsuleWindow,
  getCapsuleWindowOptions,
  type BrowserWindowCtorLike,
  type CapsulePayload,
  type CapsuleWindowLike,
} from '../electron/capsuleWindow.ts';
