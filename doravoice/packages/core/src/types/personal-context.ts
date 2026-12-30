export const DORAVOICE_EVENT_MAX_BYTES = 3800;

export interface DeicticCalloutFocus {
  step: number;
  target_text: string;
}

export interface DeicticFocusResult {
  emphasized_text: string[];
  typed_notes: string[];
  callouts: DeicticCalloutFocus[];
  gesture_kinds: string[];
  surrounding_text: string;
}

export interface PersonalContextScene {
  app_id: string;
  app_name: string;
  window_title?: string | null;
}

export interface PersonalContextHabit {
  tool: string;
  color: string;
  overrode_preset: boolean;
}

export interface PersonalContextEvent {
  schema: 'personal-context/v1';
  id: string; // "evt_<12hex>"
  t_start: string; // ISO-8601 UTC ms
  t_end: string; // ISO-8601 UTC ms
  modality: 'speech' | 'visual_focus' | string;
  producer: 'doravoice' | string;
  scene: PersonalContextScene;
  intent: 'speech.dictate' | string;
  focus: DeicticFocusResult;
  habit?: PersonalContextHabit;
  redacted_count: number;
  artifact_ref?: string;
}

export interface AuditLogEntry {
  ts: string; // ISO-8601 UTC ms
  reader: 'doravoice' | string;
  client?: string;
  tool?: string;
  since_hours?: number;
  query?: string;
  app_id?: string;
  modality?: string;
  returned_count: number;
}
