export type AudioDeviceKind =
  | 'builtin'
  | 'bluetooth_hfp'
  | 'bluetooth_a2dp'
  | 'usb'
  | 'virtual'
  | 'audioinput'
  | 'audiooutput'
  | 'unknown';

export interface AudioInputDeviceInfo {
  id: string;
  label: string;
  kind?: AudioDeviceKind;
  isDefault?: boolean;
  isBluetooth?: boolean;
  isBuiltIn?: boolean;
  sampleRateHz?: number;
}

export interface AudioOutputDeviceInfo {
  id: string;
  label: string;
  kind?: AudioDeviceKind;
  sampleRateHz?: number;
  isDefault?: boolean;
  isBluetooth?: boolean;
  isBuiltIn?: boolean;
}

export interface BluetoothMicSelectionResult {
  selected: AudioInputDeviceInfo | null;
  bypassedBluetooth: boolean;
  bluetoothOutputActive: boolean;
  bluetoothOutputSampleRateHz: number | null;
  reason: string;
}

export interface BluetoothMicGuardOptions {
  preferBuiltInMicOverBluetooth?: boolean;
}

const BT_PATTERNS = [
  /bluetooth/i,
  /airpods/i,
  /hands[-\s]?free/i,
  /\bhfp\b/i,
  /\bhsp\b/i,
  /\bsco\b/i,
  /headset/i,
  /freebuds/i,
  /wh-1000/i,
  /wf-1000/i,
  /bose\s+qc/i,
  /beats/i,
];

const BUILTIN_PATTERNS = [
  /built[-\s]?in/i,
  /internal/i,
  /macbook/i,
  /imac/i,
  /内置/,
  /microphone array/i,
  /realtek/i,
  /\bdmic\b/i,
  /intel smart sound/i,
];

export class BluetoothMicGuard {
  private readonly defaultPreferBuiltIn: boolean;

  constructor(options: BluetoothMicGuardOptions = {}) {
    this.defaultPreferBuiltIn = options.preferBuiltInMicOverBluetooth ?? true;
  }

  static isBluetoothLabel(label: string): boolean {
    return BT_PATTERNS.some((re) => re.test(label));
  }

  static isBuiltInLabel(label: string): boolean {
    return BUILTIN_PATTERNS.some((re) => re.test(label));
  }

  static classifyInputKind(device: AudioInputDeviceInfo): AudioDeviceKind {
    if (device.isBluetooth || device.kind === 'bluetooth_hfp') return 'bluetooth_hfp';
    if (device.isBuiltIn || device.kind === 'builtin') return 'builtin';
    if (device.kind && device.kind !== 'audioinput') return device.kind;
    if (BluetoothMicGuard.isBluetoothLabel(device.label)) return 'bluetooth_hfp';
    if (BluetoothMicGuard.isBuiltInLabel(device.label)) return 'builtin';
    if (/usb/i.test(device.label)) return 'usb';
    if (/blackhole|loopback|virtual|soundflower/i.test(device.label)) return 'virtual';
    return 'unknown';
  }

  static classifyOutputKind(device: AudioOutputDeviceInfo): AudioDeviceKind {
    if (device.isBluetooth || device.kind === 'bluetooth_a2dp') return 'bluetooth_a2dp';
    if (device.isBuiltIn || device.kind === 'builtin') return 'builtin';
    if (device.kind && device.kind !== 'audiooutput') return device.kind;
    if (BluetoothMicGuard.isBluetoothLabel(device.label)) return 'bluetooth_a2dp';
    if (BluetoothMicGuard.isBuiltInLabel(device.label)) return 'builtin';
    return 'unknown';
  }

  selectInputDevice(
    devices: Array<AudioInputDeviceInfo | AudioOutputDeviceInfo>,
  ): AudioInputDeviceInfo | null;
  selectInputDevice(opts: {
    preferBuiltInMicOverBluetooth: boolean;
    inputs: AudioInputDeviceInfo[];
    outputs?: AudioOutputDeviceInfo[];
  }): BluetoothMicSelectionResult;
  selectInputDevice(
    arg:
      | Array<AudioInputDeviceInfo | AudioOutputDeviceInfo>
      | {
          preferBuiltInMicOverBluetooth: boolean;
          inputs: AudioInputDeviceInfo[];
          outputs?: AudioOutputDeviceInfo[];
        },
  ): AudioInputDeviceInfo | null | BluetoothMicSelectionResult {
    if (Array.isArray(arg)) {
      const inputs = arg.filter((d) => d.kind !== 'audiooutput');
      const outputs = arg.filter((d) => d.kind === 'audiooutput');
      const res = this.evaluateSelection({
        preferBuiltInMicOverBluetooth: this.defaultPreferBuiltIn,
        inputs,
        outputs,
      });
      return res.selected;
    }
    return this.evaluateSelection(arg);
  }

  private evaluateSelection(opts: {
    preferBuiltInMicOverBluetooth: boolean;
    inputs: AudioInputDeviceInfo[];
    outputs?: AudioOutputDeviceInfo[];
  }): BluetoothMicSelectionResult {
    const outputs = opts.outputs ?? [];
    const btOutput = outputs.find(
      (o) =>
        o.isBluetooth ||
        BluetoothMicGuard.classifyOutputKind(o) === 'bluetooth_a2dp' ||
        BluetoothMicGuard.isBluetoothLabel(o.label),
    );
    const bluetoothOutputActive = Boolean(btOutput);
    const bluetoothOutputSampleRateHz = btOutput?.sampleRateHz ?? null;

    if (opts.inputs.length === 0) {
      return {
        selected: null,
        bypassedBluetooth: false,
        bluetoothOutputActive,
        bluetoothOutputSampleRateHz,
        reason: 'no_input_devices',
      };
    }

    const classified = opts.inputs.map((dev) => ({
      dev,
      kind: BluetoothMicGuard.classifyInputKind(dev),
    }));

    const hasBtInput = classified.some((c) => c.kind === 'bluetooth_hfp');

    if (opts.preferBuiltInMicOverBluetooth) {
      const builtIn =
        classified.find((c) => c.kind === 'builtin') ??
        classified.find((c) => c.kind === 'usb') ??
        classified.find((c) => c.kind !== 'bluetooth_hfp' && c.kind !== 'virtual');

      if (builtIn) {
        const selectedDevice: AudioInputDeviceInfo = {
          ...builtIn.dev,
          isBluetooth: builtIn.dev.isBluetooth ?? false,
          isBuiltIn: builtIn.dev.isBuiltIn ?? builtIn.kind === 'builtin',
        };
        return {
          selected: selectedDevice,
          bypassedBluetooth: bluetoothOutputActive || hasBtInput,
          bluetoothOutputActive,
          bluetoothOutputSampleRateHz,
          reason:
            bluetoothOutputActive || hasBtInput
              ? 'locked_builtin_mic_to_preserve_a2dp_stereo'
              : 'selected_builtin_mic',
        };
      }
    }

    const defaultEntry =
      classified.find((c) => c.dev.isDefault) ?? classified[0];

    return {
      selected: {
        ...defaultEntry.dev,
        isBluetooth:
          defaultEntry.dev.isBluetooth ?? defaultEntry.kind === 'bluetooth_hfp',
      },
      bypassedBluetooth: false,
      bluetoothOutputActive,
      bluetoothOutputSampleRateHz,
      reason: 'selected_default_input',
    };
  }
}

export function selectPreferredInputDevice(
  devices: Array<AudioInputDeviceInfo | AudioOutputDeviceInfo>,
  opts?: BluetoothMicGuardOptions,
): AudioInputDeviceInfo | null {
  return new BluetoothMicGuard(opts).selectInputDevice(devices);
}
