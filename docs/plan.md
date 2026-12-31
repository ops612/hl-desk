# Desktop app (clipboard, screenshot, notes): build plan

Status: draft, waiting for go. No code yet.
Asked by: director, 2026-11-17 (WhatsApp, "Can we make an OS app").
Director's computer: Mac. Build Mac first; Windows comes from the same code.

## Goal

One app installed on the computer, with exactly three features:

1. Clipboard history for text. Every copied item is kept and auto-deleted after 1 day. The user can change the time.
2. Screenshot with markup: numbered markers, pen, crop. The finished image can be dragged into another app.
3. Quick notes.

Done means: the director installs it on his Mac, and all three features work there without help.
Approach: build once, use forever. Few dependencies, no server, no account, nothing to keep online.

## How we build it

- Tauri 2: one codebase, uses the browser engine already in macOS (WebKit) and Windows (WebView2), so security fixes come from Apple and Microsoft, not from us. Installer about 10 MB, low memory in the tray.
- Lives in the menu bar (Mac) / tray (Windows). One shortcut opens the window with three tabs.
- All data stays on the computer, in a local SQLite file.
- GitHub Actions builds the Mac installer (universal: Apple Silicon and Intel) and the Windows installer, so no Mac is needed here to build.
- Mac signing and notarization reuse the existing Developer ID certificates and App Store Connect key (already used for HKDP Messages desktop, 2026-11-13).

## Mac-specific points

- Screenshots need the Screen Recording permission: macOS asks once, the director clicks Allow.
- Clipboard: macOS has no "copied" event, so the app checks the clipboard's change counter ten times a second (very cheap: one integer; the content is read only when it changed).
- Password managers mark their copies as concealed (org.nspasteboard.ConcealedType); the app skips those.
- Testing on a real Mac: nobody here has one. Options: the director tests each build, or a colleague with a Mac. Decide before step 2.

## Steps (rough estimates, to be checked after step 1)

| # | Step | Rough time | Check |
|---|------|-----------|-------|
| 1 | [x] New private repo, Tauri skeleton, menu bar icon, signed Mac + Windows installers built by GitHub Actions (done 2026-11-17, b829a36; Windows job runs by hand only) | 1-2 days | Mac .dmg installs with no warning; Windows installer opens an empty window |
| 2 | [x] (built 2026-11-17, integrate branch; not yet tried on a Mac) Clipboard: watch copies, store, search, pin, auto-delete timer, setting for the time, skip concealed copies | 3-4 days | Copy 10 items, set 1 minute, all unpinned items gone after 1 minute |
| 3 | [x] (built 2026-11-17, integrate branch; not yet tried on a Mac) Screenshot: capture area by shortcut, editor with number, pen, crop, undo, copy, save, drag-out | 5-7 days | Mark a capture with 1-2-3, crop it, drag it into WhatsApp |
| 4 | [x] (built 2026-11-17, integrate branch; not yet tried on a Mac) Notes: list, editor, autosave, search | 1-2 days | Note survives quitting and reopening the app |
| 5 | (installers ready 2026-11-17: v0.1.0 on ops612/hl-desk-releases; waiting on the director) Install on the director's Mac, fix what he finds | 2-3 days | He uses all three features without help |

Total: about 2-3 weeks. Drag-out and screen capture are the riskiest parts, so step 3 starts with a small spike (a quick test build) for both.

## Costs

- Tauri and add-ons: free, open source.
- Apple Developer account: already paid; existing Developer ID certificates reused. US$0 extra.
- Windows code-signing certificate: not needed (director is on Mac). Windows users would click "More info, Run anyway" once.
- GitHub Actions: Mac build minutes count about 10x on private repos; a few builds a month fit the free minutes.

## Open decisions (recommended first)

1. Repo: new private repo in the hobbyland-apps org.
2. Mac tester: the director tests each build (simplest), or a colleague with a Mac.
3. Name: placeholder "HL Desk" until the director picks one.
4. Auto-updates: not in the first version; add the Tauri updater later if he keeps using it.

## Decision log

- 2026-11-17: Researched existing tools first; Raycast + Snagit (or free per-OS tools) already cover the three needs. Building chosen because the director asked for our own app.
- 2026-11-17: Only the director's three requirements, nothing extra. Data stays local; clipboard skips password-manager copies.
- 2026-11-17: Tauri over Electron for the build-once-use-forever approach: system browser engine gets OS security updates, small and light. Electron was briefly chosen for reuse of the tracker app's setup, then dropped.
- 2026-11-17: "OS app" means an app installed on the computer (not a website). Director is on Mac: Mac first, Windows from the same code.
- 2026-11-17: Mac signing reuses the existing Apple Developer ID certificates; no new Apple cost.
- 2026-11-17: The director tests each Mac build on his own Mac.
- 2026-11-17: Mac only for now: the Windows CI job runs only by hand; no local Rust install; all compiling in CI.
- 2026-11-17: Built all three features the same day as parallel agents, merged on one branch. Code review fixes: the editor saves on Esc and on close; Delete in the clipboard search edits the search text; open captures are not cleaned up. Left for later: editor size on a second display, one shared SQLite connection for screenshots.
- 2026-11-17: Windows version next. Area capture on Windows uses our own overlay (capture the screens with xcap, freeze them in a full-screen window, drag a rectangle) so it works like the Mac one; the Windows Snipping Tool route was rejected because it only puts the image on the clipboard. Clipboard skips copies that password managers mark as private on Windows too. Installer stays unsigned (one "Run anyway" at install). Tested on this Windows laptop.
- 2026-11-17: Windows overlay is one window per monitor (not one window across the whole desktop), because one web view has a single pixel ratio and monitors can have different scale factors. The crop uses the frozen image's own pixel size, so it matches physical pixels at any scale. The Windows build now also runs on every push to main. The popover opens in the bottom-right corner above the taskbar on Windows.
- 2026-11-17: Windows version merged (#2) after an end-to-end test on a Windows PC; the first Windows build failed because image bytes reached the page as a number array.
- 2026-11-17: Downloads published: public repo ops612/hl-desk-releases with a GitHub Pages download page and fixed latest-release links; v0.1.0 released from main c8f4af3. Steps in docs/release.md.
- 2026-11-17: UX study of CleanShot X, Snagit, Shottr, ShareX, Snipping Tool, macOS screenshots, Maccy, Raycast, Paste, Ditto, Win+V, Quick Note, Raycast Notes and Tot saved in docs/ux-study.md. Scope rule: build only what serves the director's three requirements; everything else parked in docs/ideas.md.
- 2026-11-17: 0.1.3 approved: instant capture overlay and no silent cancel; select/delete markers and a Drag to share bar; Keep change with Undo and a "Copied" notice; pin to keep the popover open and dated notes; capture-key setting (Print Screen / Cmd+Shift+4, guided) plus "Mark up in HL Desk" after a device screenshot. Keep change uses Undo, not a confirm.
- 2026-11-17: 0.1.3 Windows test fixes: the magnifier worked but sampled only 15 px (a flat colour on plain wallpaper), now 21 px with centre guide lines; the toast is built hidden, shown without taking the focus once its page has drawn (closed and logged if it never does), top-right on Windows (Windows notifications cover the bottom-right), 8 s for a device screenshot; Keep Undo puts rows back with their own id, time and pin, logs the change and the undo, and the undo bar stays while hovered. Pre-created overlay windows skipped for now (needs a reusable page and session flow, not testable without Rust here). macOS Screen Recording card shared by the Screenshot tab and the welcome: list picture, Open Screen Recording settings, re-check on focus, asks once more per start, One more step with Restart HL Desk.
- 2026-11-17: GitHub Actions free minutes ran out on the account; to keep cost at zero the code repo ops612/hl-desk was made public (full-history secret scan clean). Signing secrets stay in GitHub's encrypted secrets.
- 2026-11-17: 0.1.3 tested on a Windows 10 PC (capture, magnifier, cancel notice, marker/pen delete, drag to share, Win+Shift+S prompt, Keep undo, copy closes at once, pin, notes). Code review: 10 findings, 0 high; 9 fixed. Windows 10 snips come from svchost.exe and count when the copy is image-only. macOS untested on a real Mac.
- 2026-11-18: 0.1.6 released (director's feedback: clipboard keeps images and files; voice to text in Notes via the computer's dictation; owner's idea: clearer update card). Tested on Windows 10. Review: 0 high, 3 medium (image file names reused by ids, file-exists check can hang on offline network paths, Esc/Stop does not stop OS dictation) and 5 low, all queued for 0.1.7. Translation (offline, Mozilla models) planned for 0.1.7 after a mockup.
- 2026-11-18: 0.1.7 scope is the director's translation request (select text and copy twice for a translation card; translate a screenshot with one click), plus the 0.1.6 review fixes. Owner approved the mockup: a card by the pointer with Copy and a language picker, a Translate button in the screenshot editor with a side panel, and a one-time model download per language pair. A bubble on every text selection was rejected (needs Accessibility permission on macOS, pops up too often). Built-in dictation stays; offline Whisper parked.
- 2026-11-18: Translation runs offline with Mozilla's Bergamot engine (Firefox's WASM build, bundled) and Mozilla's v2.0 models (MPL-2.0, notice in THIRD_PARTY_NOTICES.md and Settings). Spike passed in Chromium and in real Safari on a macOS runner; the engine needs WebAssembly SIMD, so translation needs Safari 16.4 or later (macOS 13.3, or 11-12 with Safari updated). Pairs: Chinese (Traditional) to English, Chinese (Simplified) to English, English to Chinese (Traditional). One pair loaded at a time; the worker stops after 2 minutes idle.
- 2026-11-18: Models are mirrored on our own release models-v1 in ops612/hl-desk-releases (not marked latest), byte-identical with pinned sha256, because Mozilla's attachment URLs may be removed when Firefox ships newer models.
- 2026-11-18: Screenshot text recognition uses the system OCR (macOS Vision, Windows.Media.Ocr); Windows needs a Chinese OCR language pack for Chinese and shows a hint when it is missing.
- 2026-11-18: Owner priority: finish and release 0.1.7 for macOS first, Windows after. The macOS-only release keeps the Windows 0.1.6 installer on the release so the Windows download link works; Windows 0.1.6 shows "Could not check for updates" until Windows 0.1.7 ships. Owner said to release when checks pass without asking again.
- 2026-11-18: 0.1.7 released for macOS only (07:14 UTC), then 0.1.8 for macOS and Windows (08:16 UTC). The Windows hand test of 0.1.7 found the translation card never hid (shown with a raw SetWindowPos that Tauri does not track); 0.1.8 hides it with the OS call and joins wrapped OCR lines into paragraphs before translating.
- 2026-11-18: Releases go up as a draft, files are uploaded one by one with retries (GitHub upload timeouts), and only then the release is published as latest, so the latest release never lacks latest.json.
- 2026-11-18: Windows voice typing (Win+H) fails on the owner's PC with "Something went wrong" even with a working headset, an English (United States) first language and reachable speech servers. Offline voice to text with whisper.cpp was added as an opt-in for Windows ("Offline mode" under Voice to text in Settings): English only, model ggml-base.en (148 MB, sha256-pinned, downloaded once), off by default; macOS keeps Apple's dictation.
- 2026-11-18: The owner's processor (i7-3630QM, 2012) has AVX but not AVX2, so whisper.cpp is built AVX-only with F16C and the switch is disabled on processors without AVX/F16C. On that PC a 62 s recording took 201 s to transcribe; 0.1.9 ships with that speed (opt-in, owner only) and a smaller or quantized model is being measured for 0.1.10.
- 2026-11-18: 0.1.9 design pass, all from owner-approved mockups: HL logo before "DESK"; thin lines between list rows; "?" Guide button; in-app What's new screen from the Updated bar; welcome rows for Translate and Voice to text; icons on tabs, search and filters; icon tiles on text and link rows; a capture card on the Screenshot tab; "Type a note" and "Speak a note"; a voice footer that only says Listening once the microphone is recording, with bars from the real level, "No sound. Check your mic." after 3 s of silence and no bars for Windows voice typing; short ease-out transitions (120-220 ms, off with reduced motion).
- 2026-11-20: A capture with HL Desk's own key is copied to the clipboard at once and no editor window opens; a corner notice "Copied to clipboard" (about 4 s) has Mark up to open the editor. Device screenshots keep their Mark up offer. Shipped as 0.1.10 on its own; the offline voice work moves to 0.1.11.
- 2026-11-23: A Translate window (Ctrl+Shift+1 or Cmd+Shift+1, also a header button) lets staff type or paste text and get a live offline translation with Copy and Read aloud, like the Bob app on macOS; it opens empty and stays on top. Shipped as 0.1.11; the offline voice work moves to 0.1.12. An AI translation engine is a later, separate decision.
- 2026-11-23: The screenshot editor gets a Copy text button that reads the text in a capture (same OCR as Translate) and copies it as plain text, like Bob's screenshot OCR. The pen cursor becomes a dot in the chosen colour so it is told apart from the crop crosshair. Both ship in 0.1.12; the offline voice work follows in its own release.
- 2026-11-23: Copy text and the editor's Translate read only the words inside an applied crop (word boxes from the OCR on both systems; a word counts when its centre is inside, so a line with only a thin top or bottom sliver visible is dropped).
- 2026-11-23: An AI translation result (Claude Haiku through the company gateway, which holds the key and caps HL Desk at USD 20 a month) shows under the offline one in the Translate window and the copy-twice card; on by default, can be turned off in Settings, and the app never holds the provider key. Shipped as 0.1.13.
- 2026-12-04: Screenshots: a gallery click copies (a pencil opens the editor), edits copy by themselves when leaving the editor or closing it, and copies are scaled to a "Copy size" (Full / Medium 1920 px, default / Small 1280 px) since a clipboard image is raw pixels. New Compress window (header button): photos to "name (small).jpg" next to the original. Also videos (system encoders: avconvert on macOS, Media Foundation on Windows, no ffmpeg) and PDFs (pictures inside redone as JPEG; CMYK left alone); levels Large / Medium / Small. Shipping as 0.1.15.
- 2026-11-23: Settings > Shortcuts lets each person change the open, capture and translate shortcuts by clicking the key and pressing a new combination; a combination already in use is refused and the old one kept, a changed key is tinted, and one Reset all to defaults restores them. Shipped as 0.1.14.
- 2026-12-28: Speak to type approved from a drawing (director's request: speech to text like the open-source app Handy, with a choice of language and Traditional or Simplified Chinese). A 4th shortcut (Ctrl/Cmd+Shift+D) listens in any app and the words are typed at the cursor; a bar at the bottom of the screen shows the state and never takes the keyboard. The engine is Handy's, transcribe.cpp, on Windows and macOS, with Qwen3-ASR 0.6B (30 languages); it replaces whisper.cpp and its English-only model, and PR #19 is closed. Off by default; the model is downloaded once.
- 2026-12-28: Words are typed as key events, not pasted, so the clipboard is never touched. Where typing cannot arrive (an app running as administrator, the desktop, or the person moved to another window) the text is copied and the bar says so. Neither system tells whether a text field took the keys, so the words are also kept in HL Desk's own clipboard history. Line breaks become spaces, because a line break in a chat sends the message.
- 2026-12-28: Silence and noise are found by Silero VAD before the model runs, because speech models invent words for silence. Traditional Chinese follows Hong Kong usage with the everyday forms (群 衛 說, not 羣 衞 説).
- 2026-12-28: On an i7-3630QM (2012, AVX and F16C, no AVX2) the engine's own Windows build falls back to a version without F16C. We build the missing one in CI (scripts/ivybridge.py): the same 3.6 s of English took 22.5 s before and 5.4 s after, while other programs were using the processor. A processor from 2013 or later has AVX2 and does not need it.
- 2026-12-28: Prompts, a 4th tab (team request: save prompts, add tags, filter, pin). A click copies the whole prompt, as in Clipboard, and the copy is not kept in the clipboard history. Several tags can be chosen at once and only tags that still leave a prompt are offered. A tag exists as long as a prompt has it, so there is no tag list to manage. Prompts stay on the computer they were written on, as notes do; sharing them between people was not asked. Shipping as 0.1.22.
- 2026-12-31: Sync between a person's own computers (team request: the clipboard "and stuff" on another MacBook with the same account), approved from a drawing. It changes two early decisions (no server, no account), so it is off until a person signs in with the Hobbyland staff sign-in and has the tick "HL Desk sync". Contents are locked on the computer; the service only passes them on. Another computer's copy shows in the list and never replaces what is on the clipboard. Design and steps: docs/sync-plan.md. Shipping as 0.1.23.
