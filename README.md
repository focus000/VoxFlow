# VoxFlow

VoxFlow is a 100% local, zero-configuration voice input method for Linux, Windows, macOS, and iOS. Press and speak in any text field to stream live inline ghost text and commit cleaned, self-corrected, context-formatted text in under `125 ms` after key release without external servers or cloud APIs.

## What Changes for the User

- **Zero Configuration**: VoxFlow works immediately after OS input method activation. It has zero model pickers, zero Whisper or LLM size menus, zero inference server URLs, zero API key forms, zero manual spoken-language switches, and zero analytics dashboards.
- **100% Local Privacy**: Audio capture, voice activity detection, streaming speech preview, final recognition, personal lexicon matching, and post-ASR refinement execute entirely on-device. Password and secure input fields activate a hardware lock shield that bypasses history and lexicon learning completely.
- **Thought-to-Polished-Text Intelligence (`FastPolish`)**: Removes English and Chinese disfluencies (`"um"`, `"uh"`, `"嗯"`, `"那个"` while keeping lexical `"I like Rust"` and `"那个架构图"`), resolves mid-sentence backtracking (`"tomorrow at 3 wait no 4 pm"` -> `"tomorrow at 4:00 PM"`), formats spoken lists and emails, adapts register across 5 auto-detected app profiles (`CodeIde`, `TerminalCli`, `ChatMessaging`, `Email`, `ProseDocument`) plus `SelectedTextCommand` voice rewriting, locks Traditional/Simplified Chinese script to locale, and enforces Voxt's 12 deterministic post-polish safety checks (`25/25` exact match on `eval/vf_eval_25.json` in `0.024 ms` median).
- **Zero-Friction Gestures and Five Formal Session Invariants**:
  - `0 ms` capture start backed by a `600 ms` lock-free pre-roll ring (`0` clipped onset samples), `80 Hz` 4th-order Butterworth high-pass filtering, `-23 dBFS` speech-gated whisper AGC (`+12 dB` boost at `-42 dBFS`), and a `-1 dBFS` soft-knee limiter.
  - `220 ms` Push-to-Talk vs Toggle-to-Talk hysteresis, `<= 300 ms` double-tap (`28 pt` swipe-up on iOS) Hands-Free Lock, `< 1 ms` universal `Esc` cancel, `<= 4 s` Two-Stage Undo (`polished -> raw -> empty`), and `15 s` implicit post-commit user-edit dictionary learning (`UserLexicon`).
  - Verified across `180,000` adversarial transitions (`0` violations) for `NoFocusSteal`, `ZeroOrphanPreedit`, `ClipboardIntegrity`, `UniversalInterruptibility`, and `MicClosedWhenIdle`.

## Install from Release (`v0.1.2`)

Direct release downloads on [`GitHub Release v0.1.2`](https://github.com/focus000/VoxFlow/releases/tag/v0.1.2):

- **macOS 15+ (`arm64` + `x86_64` Universal, `InputMethodKit` + CoreML ANE + Launchpad)**:
  - Direct installers: [`VoxFlow-v0.1.2-macos-universal.pkg`](https://github.com/focus000/VoxFlow/releases/download/v0.1.2/VoxFlow-v0.1.2-macos-universal.pkg) | [`VoxFlow-v0.1.2-macos-universal.dmg`](https://github.com/focus000/VoxFlow/releases/download/v0.1.2/VoxFlow-v0.1.2-macos-universal.dmg)
  - One-line installer (downloads and SHA-256-verifies the universal `.pkg`, installs `/Applications/VoxFlow.app` in **Launchpad** and `/Library/Input Methods/VoxFlow.app`, registers **VoxFlow** in macOS Input Sources, and opens the **Welcome to VoxFlow** window automatically with built-in 100% On-Device Apple ANE speech recognition and Rust `FastPolishEngine`):
    ```bash
    curl -fsSL https://raw.githubusercontent.com/focus000/VoxFlow/v0.1.2/platforms/macos/install-macos.sh | bash
    ```
  - Click **Allow Microphone & On-Device Speech** in the Welcome window (or launch **VoxFlow** anytime from **Launchpad** or the menu bar waveform icon), then hold `Fn` in any text field to speak.
- **iOS 18+ (`arm64`, `A15..A19`, Keyboard Extension + CoreML ANE + Dynamic Island)**:
  - Direct `.ipa` for **SideStore / AltStore / Feather / Sideloadly** (no Mac or Xcode needed): [`VoxFlow-v0.1.2-ios-arm64.ipa`](https://github.com/focus000/VoxFlow/releases/download/v0.1.2/VoxFlow-v0.1.2-ios-arm64.ipa)
  - Keep App Extensions enabled during sideloading, then follow [`docs/INSTALL_IOS.md`](docs/INSTALL_IOS.md) to toggle **Allow Full Access** (`ipc.shm` `mmap` sandbox requirement with `0` network calls) and arm the Dynamic Island session.
- **Linux (`x86_64`, Ubuntu / Debian `.deb` & Standalone Tarball, `Fcitx5` & `IBus`)**:
  - Direct packages: [`voxflow_0.1.2_amd64.deb`](https://github.com/focus000/VoxFlow/releases/download/v0.1.2/voxflow_0.1.2_amd64.deb) | [`voxflow-v0.1.2-linux-x86_64.tar.gz`](https://github.com/focus000/VoxFlow/releases/download/v0.1.2/voxflow-v0.1.2-linux-x86_64.tar.gz)
  - Debian / Ubuntu `.deb` install:
    ```bash
    curl -fsSLo /tmp/voxflow_0.1.2_amd64.deb https://github.com/focus000/VoxFlow/releases/download/v0.1.2/voxflow_0.1.2_amd64.deb && sudo apt-get install -y /tmp/voxflow_0.1.2_amd64.deb
    ```
  - User-prefix zero-root install (fetches quantized `ncnn` speech models automatically):
    ```bash
    curl -fsSL https://github.com/focus000/VoxFlow/releases/download/v0.1.2/voxflow-v0.1.2-linux-x86_64.tar.gz | tar -xz -C /tmp && /tmp/voxflow-v0.1.2-linux-x86_64/install-linux.sh --user
    ```
- **Windows 10 / 11 (`x86_64`, `TSF` IME + Win32 Daemon)**:
  - Direct archive: [`voxflow-v0.1.2-windows-x86_64.zip`](https://github.com/focus000/VoxFlow/releases/download/v0.1.2/voxflow-v0.1.2-windows-x86_64.zip)
  - One-line PowerShell installer:
    ```powershell
    powershell -NoProfile -ExecutionPolicy Bypass -Command "$z=\"$env:TEMP\vf.zip\"; $d=\"$env:TEMP\vf\"; curl.exe -fsSLo $z https://github.com/focus000/VoxFlow/releases/download/v0.1.2/voxflow-v0.1.2-windows-x86_64.zip; Expand-Archive -Force $z $d; & \"$d\voxflow-v0.1.2-windows-x86_64\install-windows.ps1\""
    ```

## Hardware Acceleration Matrix

VoxFlow probes host silicon silently at startup in `0.072 ms` (`voxflow-hw`) and selects one of 7 hardware tiers (`S1`, `S2`, `A`, `B`, `C`, `D`, `E`) without prompting the user.

| Platform & Tier | Compute Engine | Key Hardware Optimizations & Errata Guards | Active Local Pipeline |
| :--- | :--- | :--- | :--- |
| **macOS 15+ Apple Silicon** (`M1..M5`, Tier `S1`) | Apple CoreML Neural Engine (`.cpuAndNeuralEngine`) | `BC1S` `(1, C, 1, S)` 4D layout with `1x1 Conv2d`, static shape buckets, `MLState` in-place KV cache, `IOSurface` ping-pong DMA, `PLD K=8` speculative verification, `M2 Pro` `x * x` rewrite (`FluidAudio #1242`), OS memory-pressure page release | `Silero VAD` + `Parakeet-EOU-120M` / `SenseVoiceSmall` (or built-in On-Device ANE `SFSpeechRecognizer`) + `FastPolish` |
| **iOS 18+ Apple Silicon** (`A15..A19`, Tier `S2`) | Split-Process CoreML ANE + `256 KB` POSIX `mmap` `SeqLock` | `< 24 MB` dirty-RAM `UIInputViewController` Keyboard Extension (`616 KB` verified C11 IPC footprint, `0` torn reads across `70.3M` reads), `group.com.voxflow.shared/ipc.shm`, `< 0.2 ms` Darwin notifications, `A16` FP16/LUT6 encoder guard (`FluidAudio #828`), Dynamic Island Live Activity | Containing App background `AVAudioSession` + 16-core ANE (`SFSpeechRecognizer` / CoreML) + `FastPolish` + thin Keyboard IPC |
| **Linux & Windows Discrete GPU** (NVIDIA / AMD / Intel Arc, Tier `A`) | `Tencent/ncnn` Vulkan 1.3 Compute (`NCNN_SIMPLEVK=ON`) | Runtime `libvulkan.so.1` / `vulkan-1.dll` loader, `VK_KHR_cooperative_matrix` (Tensor Cores / XMX / WMMA), `fp16_packed` + `fp16_storage` with FP32 accumulation guard, persistent `VkBlobAllocator` | `Silero VAD` + `StreamingZipformer` + `SenseVoiceSmall` + `FastPolish` |
| **Linux & Windows Integrated GPU** (Radeon 780M/890M, Iris Xe / Arc, Tier `B`) | Hybrid `ncnn` Vulkan iGPU + CPU SIMD | Batch encoder on Vulkan iGPU (`fp16_storage`), streaming transducer and quantized GEMM on P-core SIMD | `Silero VAD` + `StreamingZipformer-Small` + `SenseVoiceSmall-INT8` + `FastPolish` |
| **Linux & Windows x86_64 / ARM64 CPU** (Tiers `C`, `D`, `E`) | `Tencent/ncnn` Multi-ISA CPU SIMD | Single-binary runtime dispatch (`AVX-512 VNNI`, `AVX-512 FP16/BF16`, `AVX-VNNI`, `AVX2+FMA`, `NEON DotProd / I8MM / SVE2`), `mmap` zero-copy model loading, automatic `VulkanDeviceType::CpuSoftware` (`llvmpipe` / `lavapipe`) rejection (`13.7x` faster than software Vulkan) | `Silero VAD` (`312 KB`) + `StreamingZipformer-Small` (`50.5 MiB`) + `SenseVoiceSmall-INT8` (`222.3 MiB`) + `FastPolish` |

## Head-to-Head Comparison Against Voxt 2.2 and Typeless

VoxFlow measurements come from `./scripts/bench-vm.sh` on a 4-core Intel Xeon Platinum 8581C AVX-512 VM (`N = 9` warm interleaved audio runs, `N = 625` `VF-EVAL-25` runs). Full per-stage breakdowns, SHA-256 digests, and all 7 `benchmark-checklist` gates live in [`docs/BENCHMARKS.md`](docs/BENCHMARKS.md).

| Capability / Metric | VoxFlow (`v0.1.2`, Measured) | Voxt 2.2 / 2.2.1-beta | Typeless (Commercial Cloud) |
| :--- | :--- | :--- | :--- |
| **Execution & Network Requirement** | 100% local offline (`0` outbound packets) | Hybrid (local MLX/CUDA ASR; zero built-in LLM since Voxt 2.1) | 100% cloud WebSocket streaming (no offline mode) |
| **Subscription Cost** | Free & open-source (`MIT OR Apache-2.0`) | Free open-source app + paid LLM API keys or manual Ollama server | \$144/yr (\$30/mo monthly Pro; \$200/mo Ultra) |
| **Onboarding & Model Config Steps** | `0` model/server screens (works on second 1 as native OS IME) | 7-step wizard + 4..5 TCC prompts + `3.2 GB` download + manual LLM server setup | Cloud account sign-in + OS permissions |
| **Supported Platforms** | Linux (`Fcitx5`/`IBus`), Windows (`TSF`), macOS (`IMK`), iOS (`Keyboard Ext`) | macOS 15+ `arm64`, experimental Windows RTX CUDA (`0%` Linux) | macOS, Windows, Linux client, iOS, Android |
| **Windows Hardware Compatibility** | Single `27.13 MiB` `.exe` + `228 KiB` TSF DLL (`0` external DLLs; Intel, AMD, NVIDIA, ARM) | `717..960 MB` CUDA 13.5 DLLs; fails with `asr.ErrNoGPU` on all AMD and Intel PCs | Cloud client |
| **Cold Engine Startup** | `136.61 ms` (`mmap` dual-path VAD + Zipformer + SenseVoice + Polish) | `680..1,160 ms` macOS MLX; `29..75 s` ANE compile; `103.7..190.8 s` Windows CUDA PTX JIT | Network connection + cloud session handshake |
| **Stop-to-Committed Polished Text** | `70.99 ms` (`2.69 s` clip), `92.45..124.04 ms` (`5.0..5.6 s` clips) | `218..648 ms` raw ASR only; `900..1,500 ms` with cloud LLM; `2.9..6.5 s` Voxt 2.0 local LLM | `800..1,800 ms` median cloud round-trip |
| **Post-ASR Polish & `VF-EVAL-25`** | `25/25` exact match (`0.024 ms` median, `0.059 ms` P95, 12-rule `SafetyValidator`) | Uncleaned raw ASR out of the box unless external LLM configured | Cloud LLM rewrite |
| **Peak Process Memory (`VmHWM`)** | `733.83 MiB` (complete VAD + Streaming + Final ASR + Polish stack) | `3,819.5 MiB` macOS ASR alone (`4,649 MiB` Win CUDA; `1,015 MiB` for VAD alone) | Electron / native thin client + cloud |

## Repository Structure

```text
voxflow/
├── crates/
│   ├── voxflow-types/      # Branded newtypes, VoxSessionState, HardwareTier, traits (#![forbid(unsafe_code)])
│   ├── voxflow-hw/         # 7-tier silent hardware auto-profiler & Lavapipe trap guard
│   ├── voxflow-ncnn-sys/   # Safe RAII bindings to cpp/voxflow_ncnn_bridge
│   ├── voxflow-audio/      # 600ms lock-free ring, 80Hz Butterworth HPF, -23dBFS AGC, limiter, resampler, WAV
│   ├── voxflow-asr/        # NcnnSileroVad, StreamingZipformer, SenseVoiceSmall-INT8, speechFree & trimEcho
│   ├── voxflow-ctx/        # 5-profile app/URL classifier, password shield, prompt-injection sanitizer
│   ├── voxflow-dict/       # UserLexicon, Double Metaphone, Pinyin loanword skeletons, 15s implicit learner
│   ├── voxflow-polish/     # Sub-millisecond FastPolish AST/tagger, Tier-3 SLM hook, 12-rule SafetyValidator
│   ├── voxflow-core/       # Pure VoxSessionMachine reducer, HudViewModel, VoxOrchestrator, 5-invariant verifier
│   ├── voxflow-ffi/        # Exception-free C99 ABI (include/voxflow.h + module.modulemap)
│   └── voxflow-bench/      # End-to-end 7-gate benchmark CLI (hw-probe, eval-25, e2e-audio, statechart-stress)
├── cpp/voxflow_ncnn_bridge/# C++17 static bridge for Tencent/ncnn, kaldi-native-fbank, and Zipformer layers
├── platforms/
│   ├── linux/              # voxflow-linux-daemon (GTK/Wayland layer-shell/X11 HUD), fcitx5-voxflow, ibus-voxflow
│   ├── windows/            # voxflow-tsf-ime (<400KB TSF COM DLL), voxflow-win-app (Win32 Acrylic/WASAPI/UIA)
│   ├── macos/              # Swift 6 InputMethodKit bundle, CoreMLANEBridge (BC1S + MLState), .pkg & .dmg
│   └── ios/                # UIInputViewController (<24MB), 256KB POSIX mmap SeqLock, Containing App, Live Activity
├── ui/
│   ├── tokens/             # Cross-platform design tokens compiler (CSS, GTK, Apple, Win32)
│   └── simulator/          # Self-contained 4-platform interactive Voice IME workbench (index.html)
├── eval/vf_eval_25.json    # 25-case bilingual Typeless/Voxt evaluation fixture
├── docs/
│   ├── BENCHMARKS.md       # Full 7-gate benchmark report on 4-core Intel Xeon 8581C AVX-512
│   └── INSTALL_IOS.md      # iOS 18+ single-setting App Group signing, Allow Full Access, & Dynamic Island guide
└── scripts/                # fetch-models.sh, bench-vm.sh, cross-build-windows.sh, export_coreml_ane.py
```

## Build, Test, Benchmark, and Zero-Config Installation

### 1. Fetch Local Quantized Model Bundle and Speech Corpus

```bash
./scripts/fetch-models.sh
```

Downloads and SHA-256-verifies `Tencent/ncnn 20261020`, `Silero VAD` (`312 KB`), `StreamingZipformer-Small` (`50.5 MiB`), `SenseVoiceSmall-INT8` (`222.3 MiB`), and reference 16 kHz `.wav` recordings into `models/` (`models/MANIFEST.json`).

### 2. Run End-to-End Benchmarks and Core Workspace Tests

```bash
./scripts/bench-vm.sh

cargo run --release -p voxflow-bench -- hw-probe
cargo run --release -p voxflow-bench -- eval-25
cargo run --release -p voxflow-bench -- e2e-audio
cargo run --release -p voxflow-bench -- statechart-stress
RUSTFLAGS="-D warnings" cargo test -p voxflow-bench --release
```

### 3. Linux (`Fcitx5`, `IBus`, Wayland `wlr-layer-shell`, GNOME Mutter, X11)

Builds `voxflow-linux-daemon`, the native C++20 `libvoxflow-fcitx5.so` addon, and the native C11 `ibus-engine-voxflow` engine, installs them atomically into `~/.local` (or `/usr` with `--system`), enables the user `systemd` service, and reloads `Fcitx5` / `IBus`:

```bash
./platforms/linux/install-linux.sh --user

~/.local/bin/voxflow-linux-daemon --status
~/.local/bin/voxflow-linux-daemon --transcribe-wav models/sense-voice-int8/test_wavs/zh.wav --app-id org.telegram.desktop
xvfb-run -a ~/.local/bin/voxflow-linux-daemon --self-test-hud
```

### 4. Windows 10 / 11 (`TSF` COM IME DLL + Win32 Acrylic Daemon)

Cross-compiles the crash-isolated `228 KiB` `voxflow_tsf.dll` in-process TSF COM IME (`0` neural/Vulkan dependencies) and the self-contained `27.13 MiB` `voxflow-windows.exe` daemon (`NCNN_SIMPLEVK=ON` dynamic `vulkan-1.dll` + AVX-512/AVX2 SIMD, WASAPI 16 kHz capture, Per-Monitor DPI v2 Acrylic capsule, `WM_RENDERFORMAT` delayed-render clipboard guard) into `platforms/windows/dist/`:

```bash
./scripts/cross-build-windows.sh
RUSTFLAGS="-D warnings" \
  cargo test --manifest-path platforms/windows/voxflow-win-app/Cargo.toml --lib --release
```

On a Windows 10 or Windows 11 machine, run the zero-config PowerShell installer (registers TSF profiles under `HKLM` or non-admin `HKCU` and starts `voxflow-windows.exe`):

```powershell
powershell -ExecutionPolicy Bypass -File .\platforms\windows\dist\install-windows.ps1
```

### 5. macOS 15+ (`InputMethodKit` + CoreML Apple Neural Engine)

Verifies all 7 CoreML ANE graph transformations (`BC1S` `1x1 Conv2d`, per-head split `einsum`, `M2 Pro` `x * x` rewrite, static buckets, `MLState`, `PLD K=8`, `A16` `#828` guard), then builds the universal (`arm64 + x86_64`) `VoxFlow.app` Input Method bundle, `.pkg`, and `.dmg`:

```bash
python3 scripts/export_coreml_ane.py --self-test

# On macOS 15+ with Xcode 16+ (Swift 6.0+):
./platforms/macos/build-macos.sh --install
./platforms/macos/package-macos.sh --version v0.1.2
```

### 6. iOS 18+ (`UIInputViewController` Keyboard Extension + Containing App + Dynamic Island)

Runs the multi-threaded C11 POSIX `mmap` `SeqLock` + `VoxFlowFFI` verification suite (`50,000` concurrent 120Hz waveform + multilingual UTF-8 updates, `< 24 MB` dirty-RAM check, and Swift 6 static quality audit), and on macOS builds `libvoxflow_ffi.a` (`aarch64-apple-ios`) plus the Xcode project (`VoxFlowApp`, `VoxFlowKeyboardExtension`, `VoxFlowLiveActivityWidget`):

```bash
./platforms/ios/build-ios.sh
```

### 7. Interactive 4-Platform UI Simulator (`ui/simulator/index.html`)

Compiles canonical design tokens (`ui/tokens/voxflow-tokens.json`), builds the self-contained single-file HTML/CSS/JS 4-platform IME workbench (`macOS`, `Linux`, `Windows 11`, `iOS` with all 25 `VF-EVAL` cases and 14 `break-ui` stress tests), and runs headless Playwright verification:

```bash
node ui/tokens/generate-tokens.mjs
node ui/simulator/build-simulator.mjs
python3 ui/simulator/verify-workbench.py
```

Open `ui/simulator/index.html` in any browser to test Push-to-Talk, Toggle-to-Talk, Hands-Free Lock, live streaming preedit, Two-Stage Undo, password-field shields, and implicit lexicon learning across all 4 operating systems.

## License

Dual-licensed under `MIT OR Apache-2.0`.
