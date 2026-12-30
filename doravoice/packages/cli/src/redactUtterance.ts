import type { DoraVoiceUtterance } from '@doravoice/core/types';
import { SecretTextRedactor } from '@doravoice/core/privacy';

export function redactUtterance(utt: DoraVoiceUtterance): DoraVoiceUtterance {
  let addedRedactions = 0;

  const cleanRes = SecretTextRedactor.redactText(utt.clean_text);
  addedRedactions += cleanRes.count;

  const rawRes = SecretTextRedactor.redactText(utt.verbatim_raw);
  addedRedactions += rawRes.count;

  const appNameRes = SecretTextRedactor.redactText(utt.scene.app_name);
  addedRedactions += appNameRes.count;

  const titleRes = SecretTextRedactor.redactText(utt.scene.window_title);
  addedRedactions += titleRes.count;

  const segments = utt.segments.map((seg) => {
    const sRaw = SecretTextRedactor.redactText(seg.raw);
    const sClean = SecretTextRedactor.redactText(seg.clean);
    addedRedactions += sRaw.count + sClean.count;
    return {
      ...seg,
      raw: sRaw.redacted,
      clean: sClean.redacted,
    };
  });

  return {
    ...utt,
    scene: {
      ...utt.scene,
      app_name: appNameRes.redacted,
      window_title: titleRes.redacted,
    },
    verbatim_raw: rawRes.redacted,
    clean_text: cleanRes.redacted,
    segments,
    redacted_count: Math.max(utt.redacted_count ?? 0, addedRedactions),
  };
}
