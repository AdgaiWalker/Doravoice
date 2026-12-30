import { contextBridge, ipcRenderer } from 'electron';
import type { CapsulePayload } from './capsuleWindow.ts';

export interface MicControlPayload {
  action: 'start' | 'stop';
}

export interface MicChunkPayload {
  buffer: ArrayBuffer;
  rmsDbfs?: number;
  capturedAtMs?: number;
}

export interface AudioDeviceDescriptor {
  id: string;
  label: string;
  kind?: string;
}

export interface SelectInputDeviceRequest {
  inputs: AudioDeviceDescriptor[];
  outputs: AudioDeviceDescriptor[];
}

export interface SelectInputDeviceResponse {
  selectedId: string | null;
  bypassedBluetooth: boolean;
  reason: string;
}

contextBridge.exposeInMainWorld('doravoiceCapsule', {
  onUpdate(listener: (payload: CapsulePayload) => void): () => void {
    const handler = (_event: unknown, payload: CapsulePayload) => listener(payload);
    ipcRenderer.on('capsule:update', handler);
    return () => {
      ipcRenderer.removeListener('capsule:update', handler);
    };
  },
  copyToastText(text: string): void {
    ipcRenderer.send('capsule:copy-toast', text);
  },
});

contextBridge.exposeInMainWorld('doravoiceAudio', {
  onMicControl(listener: (cmd: MicControlPayload) => void): () => void {
    const handler = (_event: unknown, cmd: MicControlPayload) => listener(cmd);
    ipcRenderer.on('audio:mic-control', handler);
    return () => {
      ipcRenderer.removeListener('audio:mic-control', handler);
    };
  },
  sendPcmChunk(payload: MicChunkPayload): void {
    ipcRenderer.send('audio:pcm-chunk', payload);
  },
  selectInputDevice(
    devices: SelectInputDeviceRequest,
  ): Promise<SelectInputDeviceResponse> {
    return ipcRenderer.invoke('audio:select-input-device', devices);
  },
  getWorkletCode(): Promise<string> {
    return ipcRenderer.invoke('audio:get-worklet-code');
  },
});
