# Third-Party Notices and Attributions

DoraVoice (`doravoice-rs`) incorporates and adapts designs, contracts, and code patterns from the following open-source projects. All upstream copyright notices and license conditions are preserved below.

---

## 1. cjpais/Handy

- **Repository**: https://github.com/cjpais/Handy
- **License**: MIT License
- **Copyright**: Copyright (c) 2025 CJ Pais
- **Used/Adapted Components**:
  - Receipt-sequenced lazy-promise clipboard paste transaction (`crates/os/src/macos_paste.rs`)
  - `IsSecureEventInputEnabled()` monitoring & shadow shortcut fallback (`crates/os/src/macos_hotkey.rs`)
  - Framed binary IPC protocol (`crates/core/src/protocol.rs`) and isolated `--worker` engine supervisor (`apps/desktop`)
- **Trademark Note**: The Handy name, logo, icon, and brand assets are excluded from the MIT grant; DoraVoice uses its own distinct branding and asserts no endorsement.

### MIT License

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

---

## 2. anomalyco/hex

- **Repository**: https://github.com/anomalyco/hex
- **License**: MIT License
- **Copyright**: Copyright (c) 2026 Christopher Langton
- **Used/Adapted Components**:
  - Compact Cargo `[profile.dev]` configuration (`Cargo.toml`)
  - `AXUIElementSetMessagingTimeout(0.25)` bounded macOS Accessibility probe & caret bounds pattern (`crates/os/src/macos_ax.rs`)

### MIT License

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

---

## 3. soniqo/speech-swift

- **Repository**: https://github.com/soniqo/speech-swift
- **License**: Apache License, Version 2.0
- **Used/Adapted Components**:
  - MLX Swift `Qwen3-ASR` worker contract, explicit local model directory validation (no symlinked cache directories, no implicit network downloads), and Metal cache guard (`crates/core/src/engine.rs`, `apps/desktop/src/engines/speech_swift.rs`)

---

## 4. k2-fsa/sherpa-onnx

- **Repository**: https://github.com/k2-fsa/sherpa-onnx
- **License**: Apache License, Version 2.0
- **Used/Adapted Components**:
  - Cross-platform `qwen3_asr` offline/streaming worker engine contract (`crates/core/src/engine.rs`, `apps/desktop/src/engines/sherpa_onnx.rs`)
- **Model Weights Note**: Pre-trained ASR model weights used with `sherpa-onnx` or `speech-swift` are subject to their respective upstream model licenses.

---

## 5. opus1 (pure-Rust Opus codec crate)

- **Crate**: `opus1` (`0.3`)
- **License**: BSD-3-Clause
- **Used Components**:
  - Pure-Rust RFC 7845 multi-page OggOpus encoding & decoding (`48 kHz` mono, `20 ms` frames, zero C dependencies) in `crates/core/src/audio_archive.rs`

---

## 6. fast2s (pure-Rust Traditional-to-Simplified Chinese crate)

- **Crate**: `fast2s` (`0.3`)
- **License**: MIT License
- **Used Components**:
  - Broad Traditional-to-Simplified Chinese phrase & character normalization (`to_simplified_zh`) in `crates/core/src/memory.rs`

### Apache License, Version 2.0 (Summary & Reference)

Licensed under the Apache License, Version 2.0 (the "License");
you may not use this file except in compliance with the License.
You may obtain a copy of the License at

    http://www.apache.org/licenses/LICENSE-2.0

Unless required by applicable law or agreed to in writing, software
distributed under the License is distributed on an "AS IS" BASIS,
WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
See the License for the specific language governing permissions and
limitations under the License.
