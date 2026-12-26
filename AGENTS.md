# VoxFlow Engineering Contract (`AGENTS.md`)

VoxFlow is a 100% local, zero-configuration cross-platform voice input method (Linux, Windows, macOS, iOS) powered by `Tencent/ncnn` (Vulkan + AVX-512/VNNI/AVX2/NEON) on Linux/Windows and Apple CoreML ANE on macOS/iOS.

Full specifications live in `docs/research/03-ux-and-methodology.md` and `docs/research/04-hardware-ncnn-ane-architecture.md`.

## 1. Architecture & Workspace Ownership (`architect` + `principle-foundational-thinking`)

- Sketch two candidate shapes (types, module boundaries, signatures) before writing logic. Pick the shape where each piece of state has one owner, each task has one way to do it, and callers know the least.
- Shared domain types and traits live in `crates/voxflow-types`. Do not duplicate session state, hardware tiers, context profiles, or polish contracts across crates.
- Keep commits and worker edits scoped to owned crate directories (`principle-separate-before-serializing-shared-state`). Root `Cargo.toml` already registers all workspace members.

## 2. Domain Modeling & Boundary Discipline

- **`principle-model-the-domain`**: Drive session lifecycle through `VoxSessionState` and pure reducer functions (`(VoxSessionState, VoxEvent) -> (VoxSessionState, Vec<SideEffect>)`). Scattered booleans (`is_recording`, `is_toggle`, `is_polishing`, `is_pasting`) are forbidden.
- **`principle-type-system-discipline`**: Make illegal states unrepresentable. Use branded newtypes (`SessionId`, `Millis`, `SampleRateHz`, `Decibels`) across APIs rather than raw numeric types.
- **`principle-boundary-discipline`**: Validate and parse untrusted OS, IPC, config, and FFI inputs once at the boundary. Keep `voxflow-types`, `voxflow-polish`, `voxflow-dict`, `voxflow-ctx`, and `voxflow-core` free of GUI/OS framework dependencies (no GTK, Win32, AppKit, or UIKit imports).
- **C99 FFI Rule**: Never pass C++ STL types or exceptions across `cpp/voxflow_ncnn_bridge` or `voxflow-ffi`. Catch C++ exceptions inside the bridge and return `int32_t` status codes (`0` = OK, `< 0` = error) with thread-local error strings.
- **Software Vulkan Trap**: Reject `VulkanDeviceType::CpuSoftware` (`llvmpipe` / `lavapipe`, type `3`) in production tier selection unless `VOXFLOW_TEST_SOFTWARE_VULKAN=1` is set for CI shader tests.
- **`principle-make-operations-idempotent`**: Scripts, file writes, and lifecycle commands must converge cleanly on rerun (write to temp path, verify, atomic `mv`).

## 3. Code Hygiene (`no-comments` 5-Rule Keep-List)

Strip all narration comments, section banners, commented-out code, and workaround alibis before committing. Only five comment categories may remain:

1. Legal or license headers.
2. Non-obvious behavior forced by an external OS, hardware erratum, platform API, vendor SDK, or wire protocol (`WM_RENDERFORMAT`, `zwlr_layer_shell_v1`, `NSPanel.nonactivatingPanel`, Apple A16 CoreML INT8 bug `#828`, M2 Pro ANE `pow(x,2)` bug `#1242`, iOS Jetsam dirty-RAM limit). Cite the exact OS/SDK rule. Never comment around surprises in our own code; rename or restructure instead.
3. Formatter or linter directives only when the rule is style-only or faulty (never suppress safety or correctness lints).
4. Public API contract doc comments (`///` on exported Rust/Swift/C FFI items).
5. Issue or RFC links explaining an external constraint code cannot express.

## 4. Prose & UI Copy Hygiene (`unslop`)

- Use short declarative active-voice sentences with concrete engineering nouns and measured numbers.
- One name per concept across code, docs, and UI copy.
- No trailing `-ing` participle filler clauses, vague attributions, chatbot pleasantries, or decorative emojis.
- Forbidden AI clichés: *additionally, crucial, delve, enhance, foster, landscape, pivotal, showcase, testament, underscore, vibrant, serves as, stands as, boasts, features*.
- Do not use mid-sentence dashes or mid-sentence connector colons in prose replies.

## 5. Performance & Verification (`principle-prove-it-works` + `benchmark-checklist`)

"It compiles" is never done. Verify behavior against real audio WAVs (`models/test-wavs/`), real `ncnn` weights (`models/`), and the 25-case evaluation fixture (`eval/vf_eval_25.json`). Every reported latency, RTF, WER/CER, or RAM metric must satisfy all 7 `benchmark-checklist` gates:

1. **Why not double?** Profile in an un-timed run and name the hardware/code limiter.
2. **Was it tuned?** Measure release builds (`--release`, `-O3`), stating cold vs warm weights and realistic frame sizes.
3. **Did it break physical limits?** Sanity-check against memory bandwidth, FLOPs, and Amdahl share.
4. **Did it error?** Assert 0 errors and check transcript accuracy inside the benchmark harness.
5. **Does it reproduce?** Run `N >= 5` trials and report median, min-max range, run count, and limiter.
6. **Does it matter?** Pair micro-stage numbers with end-to-end speech-end-to-commit latency (`< 120 ms` target, including `< 80 ms` FastPolish).
7. **Did it even happen?** Consume outputs inside the timed region so nothing is dead-code eliminated or skipped.

## 6. Zero-Config Voice IME UX & Design Engineering (`ui-research` Invariants)

- **Zero Configuration**: Never add model pickers, Whisper/LLM size selectors, inference server URLs, API key forms, spoken-language toggles, or WPM analytics dashboards.
- **Five Formal Session Invariants**:
  1. `NoFocusSteal`: Floating HUD never takes keyboard focus (`canBecomeKey = false` on macOS `NSPanel`, `WS_EX_NOACTIVATE` + `MA_NOACTIVATE` on Windows, `KeyboardMode::None` on Wayland `zwlr_layer_shell_v1`, `override_redirect` + empty input shape on X11).
  2. `ZeroOrphanPreedit`: `VoxSessionState::Idle` guarantees an empty IME preedit buffer.
  3. `ClipboardIntegrity`: Native IME commit (`Fcitx5`/`IBus`, `TSF`, `IMKInputController`, `UITextDocumentProxy`) mutates zero clipboard state. Tier-3 clipboard fallback restores only if clipboard sequence count matches VoxFlow's write.
  4. `UniversalInterruptibility`: `Esc` and trigger presses take effect in `< 5 ms` from any state, dropping stale async results via monotonic `SessionId`. No `isAnimating` input lockouts.
  5. `MicClosedWhenIdle`: Release desktop mic capture cleanly when idle; bypass history and dictionary learning completely when a password/secure field is focused.
- **Motion & Typography**:
  - `0 ms` audio capture start on trigger key-down (with `300 ms` pre-roll buffer).
  - Animate only compositor properties (`transform`, `opacity`, shader/canvas uniforms). Never use `ease-in` and never animate from `scale(0)` (start from `scale(0.96)`). Use `--vf-ease-out: cubic-bezier(0.23, 1, 0.32, 1)` (`160 ms` enter, `120 ms` exit) or critically damped springs (`dampingRatio: 1.0, response: 0.32s`).
  - Enforce `tabular-nums` / `.monospacedDigit()` on all timers, dB meters, and latency counters.
  - Neutral translucent HUD surfaces with warm vermilion (`hsl(8, 84%, 55%)`) record dot and cerulean (`hsl(198, 78%, 44%)`) polish sweep. Zero purple-on-dark gradients or neon borders.
  - Preserve spoken language and ZH/EN code-switching verbatim during polish unless executing an explicit `SelectedTextCommand` translation.
