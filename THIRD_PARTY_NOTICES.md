# Third-party notices

## Translation engine and language models (Mozilla Public License 2.0)

The text translation feature uses software and data from Mozilla's Firefox Translations project,
licensed under the Mozilla Public License, v. 2.0 (MPL-2.0). A copy of the licence is at
https://mozilla.org/MPL/2.0/.

- **Bergamot translator** (bundled in the app as `public/translate/bergamot-translator.js` and
  `public/translate/bergamot-translator.wasm`, unmodified):
  - JavaScript glue: mozilla-central revision ab91df22f920 (bergamot-translator v0.6.0+eea6e5a8),
    https://hg-edge.mozilla.org/mozilla-central/raw-file/ab91df22f920/toolkit/components/translations/bergamot-translator/bergamot-translator.js
  - WebAssembly build: Firefox Remote Settings collection `translations-wasm`, record
    `bergamot-translator` v3.0, sha256 a3a89d9ad0a4ed8f27bf3e403701b23f5709816f6376438503f2fa5b0182c2dc.
  - Source code: https://github.com/mozilla/translations (inference/) and
    https://github.com/browsermt/bergamot-translator
- **Engine worker** (`public/translate/engine.worker.js`): adapted from Firefox
  `toolkit/components/translations/content/translations-engine.worker.js`, MPL-2.0; source at
  https://hg-edge.mozilla.org/mozilla-central/file/tip/toolkit/components/translations/content/
- **Language models** (downloaded on first use, not bundled): Firefox Remote Settings collection
  `translations-models`, Chinese (Traditional) to English, Chinese (Simplified) to English and
  English to Chinese (Traditional), version 2.0, served unmodified from the HL Desk releases
  mirror (release `models-v1`). Files, sizes and sha256 are pinned in
  `src-tauri/src/translate.rs` (`MODELS`). Training code and model sources:
  https://github.com/mozilla/translations and https://github.com/mozilla/firefox-translations-models

## Voice to text

- **transcribe.cpp** (built into the app through the `transcribe-cpp` crate): MIT License, Copyright
  (c) the transcribe.cpp authors, https://github.com/handy-computer/transcribe.cpp; with **ggml**,
  MIT License, Copyright (c) 2023-2026 The ggml authors, https://github.com/ggml-org/ggml.

  Permission is hereby granted, free of charge, to any person obtaining a copy of this software
  and associated documentation files (the "Software"), to deal in the Software without
  restriction, including without limitation the rights to use, copy, modify, merge, publish,
  distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the
  Software is furnished to do so, subject to the following conditions: The above copyright notice
  and this permission notice shall be included in all copies or substantial portions of the
  Software. THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED,
  INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE
  AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
  DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
  OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
- **Handy** (https://github.com/cjpais/Handy), MIT License (text as above), Copyright (c) CJ Pais:
  the rules for when to convert Chinese text and the macOS link settings follow its code
  (`src-tauri/src/voice/text.rs`, `src-tauri/build.rs`).
- **Speech model** (downloaded on first use, not bundled): Qwen3-ASR 0.6B by the Qwen team, Alibaba
  Cloud, Apache License 2.0, converted to GGUF by the Handy project
  (https://huggingface.co/handy-computer/Qwen3-ASR-0.6B-gguf). Unmodified; URL, size and sha256 in
  `src-tauri/src/voice.rs` (`MODEL_URL`, `MODEL`).
- **Silero VAD** (bundled, `silero-vad-v6.2-F32.gguf`): MIT License (text as above), Copyright (c)
  2020-present Silero Team, https://github.com/snakers4/silero-vad.
- **ferrous-opencc** with the OpenCC tables (Traditional and Simplified Chinese): Apache License 2.0,
  https://github.com/BYVoid/OpenCC.
- **cpal** (microphone input): Apache License 2.0, https://github.com/RustAudio/cpal

## Sign PDF

- **PDF.js** (`pdfjs-dist`, shows the pages; its character maps, standard fonts, ICC profiles and
  wasm decoders are copied into the app under `pdfjs/`): Apache License 2.0, Copyright Mozilla
  Foundation, https://github.com/mozilla/pdf.js. The wasm decoders keep their own licences
  (OpenJPEG BSD-2-Clause, PDFium jbig2 BSD-3-Clause, qcms and QuickJS MIT), shipped next to them as
  `LICENSE_*`.
- **pdf-lib** (draws the signature, chop and text into the saved copy): MIT License, Copyright (c)
  2019 Andrew Dillon, https://github.com/Hopding/pdf-lib; with its dependencies pako (MIT, zlib),
  @pdf-lib/standard-fonts and @pdf-lib/upng (MIT) and tslib (0BSD).

## Font

IBM Plex Sans, SIL Open Font License 1.1, bundled through `@fontsource/ibm-plex-sans`.
