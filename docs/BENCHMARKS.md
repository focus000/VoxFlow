# VoxFlow End-to-End Benchmark Report

VoxFlow executes its entire voice input pipeline locally (`voxflow-hw` -> `voxflow-audio` -> `voxflow-asr` -> `voxflow-ctx` -> `voxflow-dict` -> `voxflow-polish` -> `voxflow-core`) without external inference servers or cloud API calls. All measurements in this document were captured on the 4-core Intel Xeon Platinum 8581C AVX-512 build machine by running `./scripts/bench-vm.sh` against real `Tencent/ncnn` weights (`models/`), real 16 kHz speech recordings, and the 25-case `eval/vf_eval_25.json` parity suite.

## 1. Audited Host Environment and Model Checksums

### 1.1 Hardware and Compiler Configuration (`hw-probe`)

| Parameter | Audited Value |
| :--- | :--- |
| CPU Model | `INTEL(R) XEON(R) PLATINUM 8581C CPU @ 2.10GHz` (5th-Gen Emerald Rapids, KVM) |
| Topology | 1 socket, 4 physical cores, 4 logical threads (`CPU 0..3`), `2100.0 MHz` |
| Cache Hierarchy | L1d `48 KiB` per core, L2 `2048 KiB` per core, shared L3 `266240 KiB` (`260.0 MiB`) |
| System Memory | `16009 MB` total (`15262 MB` available during run), `0 B` swap used |
| OS and Kernel | Ubuntu 24.04.5 LTS (`noble`), Linux `6.18.65 x86_64` |
| Verified SIMD Flags | `sse4_2`, `avx2`, `fma`, `f16c`, `avx_vnni`, `avx512f`, `avx512_vnni`, `avx512_bf16`, `avx512_fp16` |
| Enumerated Vulkan ICD | `gpu[0]`: `llvmpipe (LLVM 20.1.2, 256 bits)`, `vendor=0x10005`, `type=CpuSoftware`, `rough_score=4` |
| Production Tier Selection | `HardwareTier::CHighSimdCpu` (`ComputeBackend::NcnnCpuSimd`, `4` streaming threads, `4` batch threads) |
| Lavapipe Trap Proof | `software_vulkan_detected=true`, `production_rejected=true` (`VOXFLOW_TEST_SOFTWARE_VULKAN=1` selects `NcnnVulkan { device_index: 0 }` only for CI shader parity) |
| Hardware Probe Latency | `0.072 ms` median (`P95 = 0.115 ms`, `0.071..0.115 ms` across `N = 9` runs) |
| Build Profile | `cargo build --release` (`lto = "thin"`, `codegen-units = 1`, `panic = "abort"`), `g++ 13.3.0 -O3`, `ncnn 20261020` |

### 1.2 Auto-Discovered Model Bundle Audit (`286,897,954` Bytes / `273.61 MiB`)

| Role | Size (Bytes) | SHA-256 Prefix (`16` Hex) | Relative Path |
| :--- | ---: | :--- | :--- |
| `silero_vad.param` | `5,322` | `63f6ae6da5fd9a76` | `models/silero-vad/silero.ncnn.param` |
| `silero_vad.bin` | `312,368` | `f5e25dca6a759781` | `models/silero-vad/silero.ncnn.bin` |
| `zipformer_encoder.param` | `111,810` | `8025162b7d5042a4` | `models/streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.param` |
| `zipformer_encoder.bin` | `39,222,748` | `0d3678d99dbb821d` | `models/streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.bin` |
| `zipformer_decoder.param` | `439` | `cb88f5894978fd3e` | `models/streaming-zipformer-small/decoder_jit_trace-pnnx.ncnn.param` |
| `zipformer_decoder.bin` | `6,412,296` | `4d1bb6ff7176907d` | `models/streaming-zipformer-small/decoder_jit_trace-pnnx.ncnn.bin` |
| `zipformer_joiner.param` | `490` | `75f733e68e479904` | `models/streaming-zipformer-small/joiner_jit_trace-pnnx.ncnn.param` |
| `zipformer_joiner.bin` | `7,219,652` | `2ee60ac939e61494` | `models/streaming-zipformer-small/joiner_jit_trace-pnnx.ncnn.bin` |
| `zipformer_tokens.txt` | `56,317` | `a8e0e4ec53810e43` | `models/streaming-zipformer-small/tokens.txt` |
| `sense_voice_int8.param` | `161,334` | `5360612cabac83b5` | `models/sense-voice-int8/model.ncnn.param` |
| `sense_voice_int8.bin` | `233,079,284` | `21f6a09a6864175f` | `models/sense-voice-int8/model.ncnn.bin` |
| `sense_voice_tokens.txt` | `315,894` | `f449eb28dc567533` | `models/sense-voice-int8/tokens.txt` |

Note on `models/sense-voice-int8`: As recorded in `models/sense-voice-int8/README.md`, the `k2-fsa` archive (`sherpa-ncnn-sense-voice-zh-en-ja-ko-yue-int8-2025-09-09.tar.bz2`) packages the `ASLP-lab/WSYue-ASR` Cantonese, Mandarin, and English INT8 checkpoint, and its `test_wavs/` folder ships `zh.wav`, `en.wav`, `yue.wav`, and `yue-0.wav` through `yue-17.wav`. `voxflow-bench` also auto-discovers `ja.wav` and `ko.wav` when a 5-language `FunAudioLLM/SenseVoiceSmall` bundle or `--extra-wav-dir` directory is present.

## 2. Verification of All 7 `benchmark-checklist` Gates

1. **Gate 1 (Why not double?)**: `scripts/bench-vm.sh` executes a separate un-timed profiling pass (`target/untimed-profile.json`) before timed trials. Because `/proc/sys/kernel/perf_event_paranoid` is `2` on this VM, the harness captures kernel-accounted `RUSAGE_CHILDREN` and `/proc/self/stat` counters across 5 full corpus passes, recording `25.6177 s` wall time, `98.9437 s` user CPU time, `0.7535 s` kernel CPU time, `3.892x` end-to-end effective core parallelism (`3.95x..3.98x` out of `4.00x` physical cores inside `SenseVoiceSmall-INT8` final passes), `0` major page faults, `242,038` minor page faults, and `433` voluntary context switches. With `99.2%` of CPU cycles in user space and `98.8%..99.5%` 4-core OpenMP saturation, doubling speed on this 4-core `2.10 GHz` CPU is bounded by AVX-512 VNNI `vpdpbusd` INT8 matrix-multiply throughput and L3-to-L2 weight read bandwidth across the `2,106`-layer `SenseVoiceSmall-INT8` graph (`222.28 MiB` weights).
2. **Gate 2 (Was it tuned?)**: All benchmarks run `--release` (`lto = "thin"`, `codegen-units = 1`, `panic = "abort"`, C++ `-O3`), use `4` OpenMP threads (`use_packing_layout = true`, `use_int8_inference = true`, `use_mapped_model_loading = true`), feed realistic `80 ms` (`1,280`-sample @ 16 kHz) streaming chunks and `32 ms` (`512`-sample) VAD frames, and separate cold `mmap` initialization from warm interleaved runs. Tuning also uncovered two quantitative traps on Linux:
   - Rejecting Mesa `llvmpipe` software Vulkan cuts `zh.wav` final inference from `1,695.52 ms` down to `123.81 ms` (`13.7x` speedup).
   - Keeping active `libgomp` barrier spin on uncontended cores prevents `SYS_futex` sleep/wake stalls across `SenseVoiceSmall`'s `2,106` layers. Setting `GOMP_SPINCOUNT=0` dropped CPU core occupancy to `1.17x` and inflated `yue-11.wav` Stop-to-Commit latency from `70.99 ms` to `339.97 ms` (`4.79x` penalty).
3. **Gate 3 (Did it break physical limits?)**: On 4 Xeon Platinum 8581C cores at `2.10 GHz`, theoretical dual-port 512-bit `vpdpbusd` INT8 peak is `2.150 TOPS` (`1.075 TOPS` single-port) and 4-core L3 aggregate read ceiling (`~45 GB/s` per core across `260 MiB` L3) is `180.0 GB/s`. Reading `233,079,284 B` of `SenseVoiceSmall-INT8` weights once sets a hard `1.295 ms` L3 memory floor (`2.590 ms` at `90 GB/s` DDR5), and evaluating `45` LFR frames on `yue-11.wav` (`~20.98 G` INT8 ops) sets a `9.76 ms` peak VNNI compute floor. Measured `70.79 ms` (`3.29 GB/s` net weight read, mixed INT8 GEMM + FP32 LayerNorm/SANM attention/25,055-vocab CTC argmax) satisfies `within_physical_limits = true` on all `7/7` clips.
4. **Gate 4 (Did it error?)**: The harness asserts `0` errors in every subcommand (`25/25` exact string matches across `625` `VF-EVAL-25` runs, `0` errors across `63` warm audio runs, `0` phantom partials and `""` committed text on `3.00 s` silence, and `0` formal invariant violations across `180,000` statechart transitions). Verbatim streaming partial, raw ASR, and committed polished transcripts appear in Section 4.2.
5. **Gate 5 (Does it reproduce?)**: `e2e-audio` executes `N = 9` warm interleaved trials across all 7 clips (`63` runs), `eval-25` executes `N = 25` warm interleaved trials across all 25 cases (`625` runs), and `statechart-stress` executes `N = 9` trials of `10,000` events (`90,000` orchestrator + `90,000` formal host shell transitions). Every table reports `N`, `median`, `P95`, `min..max`, and the hardware limiter.
6. **Gate 6 (Does it matter?)**: During speech, `VoxtConditioningChain` (`~0.39 ms/s` of audio), `NcnnSileroVad` (`0.115..0.129 ms` per `32 ms` frame), and `StreamingZipformer` (`7.14..8.21 ms` per `80 ms` chunk) execute live as the user talks. When the user releases the hotkey (`TriggerUp`), only the final pass (`SenseVoiceSmall-INT8` + `FastPolish` + `UserLexicon` + 12-rule `SafetyValidator` + `TextInjector::commit_text`) sits on the critical path, achieving `70.99 ms` median Stop-to-Commit on short utterances (`2.69 s`) and `92.45..124.04 ms` on `5.00..5.59 s` utterances. Section 5 compares these end-to-end numbers directly against Voxt 2.2 and Voxt 2.2.1.
7. **Gate 7 (Did it even happen?)**: Every timed loop feeds emitted UTF-8 transcripts and effect counts into a FIPS 180-4 `Sha256Hasher`. Input `.wav` byte counts, input SHA-256 prefixes, consumed transcript byte counts (`62,425 B` in `eval-25`, `5,013 B` across `e2e-audio`, `474,174 B` in `statechart-stress`), and output SHA-256 digests are asserted non-zero inside the harness.

## 3. Cold `mmap` Startup and Peak Process RSS (`VmHWM`)

| Metric | Measured Value | Notes |
| :--- | ---: | :--- |
| `Silero VAD` Cold `mmap` Load (`317.7 KB`) | `1.16 ms` | Single-thread streaming LSTM state allocator |
| `StreamingZipformer` Cold `mmap` Load (`53.0 MB`) | `80.26 ms` | Encoder + Decoder + Joiner + `tokens.txt` + Aho-Corasick trie |
| `SenseVoiceSmall-INT8` Cold `mmap` Load (`233.6 MB`) | `78.75 ms` | 50-block SANM INT8 packed AVX-512 VNNI layout + `25,055` tokens |
| Full `VoxOrchestrator` Stack Cold Startup | `136.61 ms` | Hardware probe + VAD + Zipformer + SenseVoice + `UserLexicon` + `FastPolish` |
| Process RSS Before Engine Load (`VmRSS`) | `50.6 MiB` | Baseline binary + page tables |
| Process RSS After Dual-Engine Load (`VmRSS`) | `662.8 MiB` | Both streaming and batch neural models resident |
| Peak Process High-Water Mark (`VmHWM`) | `733.83 MiB` | `751,444 kB` (`751.4 MB`) across all 7 multi-lingual clips and `63` warm runs |

## 4. End-to-End Multi-Lingual Audio-to-Polished-Text Benchmark (`N = 9`)

### 4.1 Per-Stage and End-to-End Stop-to-Commit Latency (`N = 9` Interleaved Runs/Clip)

Columns `DSP Total`, `Silero VAD / 32ms`, `Zipformer 1st Partial`, and `Zipformer / 80ms Chunk` execute live during speech capture. Columns `SenseVoice Final`, `FastPolish`, and `Stop-to-Commit E2E` execute after hotkey release (`TriggerUp` -> `TextInjector::commit_text`).

| Clip ID | Audio (`s`) | DSP Total (`ms`) | Silero VAD / `32ms` (`ms`) | Zipformer 1st Partial (`ms`) | Zipformer / `80ms` (`ms`) | SenseVoice Final (`ms`) | SenseVoice Speedup (`RTFx`) | FastPolish + Safety (`ms`) | Stop-to-Commit Median (`ms`) | Stop-to-Commit P95 (`ms`) | Stop-to-Commit `Min..Max` (`ms`) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `yue-11` | `2.69` | `0.991` | `0.1163` | `29.41` | `7.53` | `70.79` | `38.0x` | `0.118` | `70.99` | `74.86` | `65.87..74.86` |
| `yue` | `5.15` | `1.956` | `0.1273` | `32.03` | `7.78` | `92.21` | `55.8x` | `0.134` | `92.45` | `123.79` | `86.50..123.79` |
| `lei-jun-5s` | `5.00` | `1.915` | `0.1267` | `34.30` | `7.14` | `118.95` | `42.0x` | `0.150` | `119.19` | `221.39` | `114.28..221.39` |
| `obama-5s` | `5.00` | `1.806` | `0.1146` | `33.01` | `7.43` | `120.01` | `41.7x` | `0.189` | `120.29` | `130.12` | `116.71..130.12` |
| `zh` | `5.59` | `2.248` | `0.1293` | `31.77` | `7.63` | `123.81` | `45.2x` | `0.131` | `124.04` | `143.97` | `109.64..143.97` |
| `en` | `7.15` | `2.938` | `0.1285` | `31.48` | `8.21` | `128.04` | `55.9x` | `0.202` | `128.44` | `147.78` | `120.39..147.78` |
| `silence-3s` | `3.00` | `1.079` | `0.1163` | `0.00` | `7.86` | `0.00` | `0.0x` | `0.000` | `0.01` | `0.01` | `0.00..0.01` |

Audio DSP conditioning (`ButterworthHpf80Hz` + `SpeechGatedAgc` + `SoftKneeLimiter` + `600 ms` `PcmPreRollRing` `9,600`-sample rewind + 9-bar `WaveformBarAnalyzer`) averaged `0.36..0.41 ms` per second of audio (`< 0.033 ms` per `80 ms` real-time frame).

### 4.2 Verbatim Transcripts, CPU Parallelism, and SHA-256 Consumption Proof

| Clip ID | Active App Profile | Input `.wav` SHA-256 (`12` Hex) | Core Util | Partials | Last Streaming Partial (Path A) | Raw SenseVoice Final (Path B) | Committed Polished Text (`VoxOrchestrator`) | Consumed Bytes & Output SHA-256 (`16` Hex) |
| :--- | :--- | :--- | ---: | ---: | :--- | :--- | :--- | :--- |
| `yue-11` | `Chat (WeChat)` (`zh-HK`) | `5aa24c1cb91e` | `3.98x` | `5` | `"某人能打一圈压磨好个右砍"` | `"无论佢提出任何嘅要求"` | `"无论佢提出任何嘅要求"` | `540 B` (`cf4326dea9e56671`) |
| `yue` | `Chat (Telegram)` (`zh-HK`) | `0960b2db54ae` | `3.96x` | `10` | `"诶给个几都表达我想搞个意思"` | `"呢几个字都表达唔到我想讲嘅意思"` | `"呢几個字都表达唔到我想讲嘅意思"` | `810 B` (`6ee1752f800d5cd8`) |
| `zh` | `ProseDocument (Feishu Docs)` (`zh-CN`) | `b77f1794fe37` | `3.97x` | `9` | `"开放时间早上九点至下午五点"` | `"开放时间早上九点至下午五点"` | `"开放时间早上九点至下午五点。"` | `729 B` (`8793ccc56e2ce18e`) |
| `en` | `ProseDocument (Notion)` (`en-US`) | `eb1eb0089044` | `3.97x` | `16` | `"THE TRAVELTY OF THEM GOD FOR THE BOY AND PRESENTED HIM THAT FIFTY PIECES OF GOOD"` | `"THEI CALLED FOR THE BOY AND PRESENTED HIM WITH FIFTY PIECIES OF SCD"` | `"THEI CALLED FOR THE BOY AND PRESENTED HIM WITH 50 PIECIES OF SCD."` | `1,188 B` (`9cc2239d344bdc97`) |
| `lei-jun-5s` | `Email (Gmail)` (`zh-CN`, `@1s..6s`) | `ad12c2ee3b2d` | `3.95x` | `11` | `"晚上好欢迎大家来参加今天晚上的活动"` | `"晚上好欢迎大家来参加今天晚上的活动"` | `"晚上好欢迎大家来参加今天晚上的活动。"` | `945 B` (`4af02c88dad95367`) |
| `obama-5s` | `ProseDocument (Notion)` (`en-US`, `@35s..40s`) | `77b34b85923c` | `3.98x` | `9` | `"AMERICA FROM KINERGAN THROUGH TWELFTH GRADE"` | `"ALL ACROSEI FROM KINTEGARTEN TROUE TTF GRAAT"` | `"ALL ACROSEI FROM KINTEGARTEN TROUE TTF GRAAT."` | `801 B` (`75676fb4cf183964`) |
| `silence-3s` | `CodeIde (VS Code)` (`en-US`) | `ea0787f65f73` | `3.96x` | `0` | `""` | `""` | `""` | `0 B` (`e3b0c44298fc1c14`) |

## 5. Head-to-Head Comparison Against Voxt 2.2 and Voxt 2.2.1

Voxt baseline measurements come directly from the source audit in `docs/research/01-voxt-teardown.md` (§1, §4.1, §10, and §11.1).

| Metric | VoxFlow (Measured, 4-Core Xeon 8581C CPU Only) | Voxt 2.2 (macOS M4 24 GB Unified Metal/ANE) | Voxt 2.2.1-beta (Windows x64 CUDA 13.5) | VoxFlow Advantage |
| :--- | :--- | :--- | :--- | :--- |
| Linux Support | Native (`Fcitx5` + `IBus` + Wayland/X11 HUD) | None (`0%` shipped) | None (`0%` shipped) | Full Linux desktop and IME coverage |
| GPU / Hardware Lock-In | Zero (runs on any x86_64/ARM64 CPU, Vulkan GPU, or Apple ANE) | Apple Silicon `arm64` + macOS 15+ only | Hard-requires NVIDIA RTX `sm_75+` + `717..960 MB` CUDA DLLs (`ErrNoGPU` on AMD/Intel) | Universal hardware support |
| Built-In Local Post-ASR Polish | Included (`FastPolish` + `UserLexicon` + 12-rule `SafetyValidator` in `0.024 ms` median) | None (local LLM deleted in Voxt 2.1; outputs uncleaned ASR without external server/API key) | None (requires external Ollama or paid cloud API) | 100% offline zero-config polish |
| Cold Engine Startup | `136.61 ms` (full dual-path stack) | `680..1,160 ms` MLX (`29,000..75,000 ms` first-load ANE compile) | `103,700..190,800 ms` first-run NVRTC PTX JIT | `5.0x..8.5x` faster than MLX; `759x..1,397x` faster than Win CUDA JIT |
| First Streaming Partial Compute | `29.41..34.30 ms` (`7.14..8.21 ms` per `80 ms` chunk) | `69 ms` (`0.6B`) to `153 ms` (`1.7B`) | Not enabled without RTX CUDA runtime | `2.0x..5.2x` lower first-partial compute |
| Short Utterance Stop-to-Commit (`~2.7 s`) | `70.99 ms` (includes ASR + `FastPolish` + IME commit) | `218 ms` (`0.6B` raw ASR only) to `648 ms` (`1.7B` raw ASR only) | `218+ ms` on RTX GPU only | `3.07x..9.13x` faster than raw ASR-only Voxt |
| Medium Utterance Stop-to-Commit (`~5.0 s`) | `92.45..120.29 ms` (100% local ASR + `FastPolish`) | `900..1,500 ms` (with cloud LLM); `2,900..6,500 ms` (Voxt 2.0 local 4B LLM) | Requires external LLM server | `7.5x..12.5x` faster than Voxt + cloud LLM |
| Peak Memory Footprint (`VmHWM`) | `733.83 MiB` (VAD + Zipformer + SenseVoice + Polish) | `3,819.5 MiB` (`3.73 GB` ASR server alone, `10.29 GB` uncapped) | `1,015 MiB` for Silero VAD alone (`4,649 MiB` RAM+VRAM with `1.7B` ASR) | `5.2x..6.3x` smaller memory footprint |

## 6. `VF-EVAL-01..25` Typeless and Voxt Parity Results (`N = 25` x `25` = `625` Runs)

- **Aggregate Accuracy**: `25/25` exact primary string matches (`100%`), `25/25` semantic `must_contain` / `must_not_contain` matches (`100%`), `0` errors across all `625` timed runs.
- **Aggregate Latency (`N = 625`)**: `median = 0.024 ms` (`24 us`), `P95 = 0.059 ms` (`59 us`), `min = 0.003 ms`, `max = 0.122 ms`, `mean = 0.026 ms` against the `55 ms` P50 and `80 ms` P95 budgets (`1,355x` below P95 budget).
- **Gate 7 Consumption Proof**: `62,425 bytes` consumed across timed runs (`sha256 = 628bf9ba2b42e07117d40a8653efd8f225f9a7ce5aeff82784a30c7fc95bcb49`).
- **Hardware Limiter**: Single-core L1d UTF-8 token scan, Double Metaphone and Levenshtein n-gram lookup, and small heap `String` allocations on Xeon 8581C at `2.10 GHz`.

| Case ID | Locale | Target App | Tier Selected | Median (`ms`) | P95 (`ms`) | `Min..Max` (`ms`) | Result |
| :--- | :--- | :--- | :--- | ---: | ---: | ---: | :--- |
| `VF-EVAL-01` | `en-US` | Slack | `Tier2NeuralEditTagger` | `0.020` | `0.038` | `0.019..0.039` | `EXACT` |
| `VF-EVAL-02` | `en-US` | Apple Mail | `Tier2NeuralEditTagger` | `0.026` | `0.031` | `0.025..0.031` | `EXACT` |
| `VF-EVAL-03` | `en-US` | Microsoft Teams | `Tier2NeuralEditTagger` | `0.023` | `0.027` | `0.022..0.027` | `EXACT` |
| `VF-EVAL-04` | `en-US` | Notion | `Tier1DeterministicAst` | `0.025` | `0.030` | `0.024..0.059` | `EXACT` |
| `VF-EVAL-05` | `en-US` | Gmail | `Tier1DeterministicAst` | `0.053` | `0.067` | `0.049..0.074` | `EXACT` |
| `VF-EVAL-06` | `en-US` | iMessage | `Tier1DeterministicAst` | `0.018` | `0.036` | `0.017..0.051` | `EXACT` |
| `VF-EVAL-07` | `en-US` | Google Docs | `Tier1DeterministicAst` | `0.014` | `0.017` | `0.013..0.018` | `EXACT` |
| `VF-EVAL-08` | `zh-CN` | Feishu Docs | `Tier1DeterministicAst` | `0.012` | `0.014` | `0.012..0.016` | `EXACT` |
| `VF-EVAL-09` | `zh-CN` | WeChat | `Tier2NeuralEditTagger` | `0.016` | `0.018` | `0.015..0.033` | `EXACT` |
| `VF-EVAL-10` | `zh-CN` | Obsidian | `Tier1DeterministicAst` | `0.025` | `0.028` | `0.025..0.029` | `EXACT` |
| `VF-EVAL-11` | `zh-TW` | Heptabase | `Tier1DeterministicAst` | `0.015` | `0.019` | `0.014..0.020` | `EXACT` |
| `VF-EVAL-12` | `zh-CN` | Outlook | `Tier1DeterministicAst` | `0.018` | `0.052` | `0.017..0.056` | `EXACT` |
| `VF-EVAL-13` | `zh-CN` | DingTalk | `Tier2NeuralEditTagger` | `0.012` | `0.016` | `0.012..0.029` | `EXACT` |
| `VF-EVAL-14` | `zh-CN` | Slack | `Tier1DeterministicAst` | `0.034` | `0.037` | `0.032..0.039` | `EXACT` |
| `VF-EVAL-15` | `zh-TW` | Obsidian | `Tier1DeterministicAst` | `0.041` | `0.056` | `0.039..0.059` | `EXACT` |
| `VF-EVAL-16` | `zh-CN` | Linear | `Tier2NeuralEditTagger` | `0.028` | `0.031` | `0.027..0.035` | `EXACT` |
| `VF-EVAL-17` | `en-US` | Slack | `Tier1DeterministicAst` | `0.075` | `0.092` | `0.072..0.122` | `EXACT` |
| `VF-EVAL-18` | `zh-CN` | Telegram | `Tier1DeterministicAst` | `0.019` | `0.023` | `0.018..0.024` | `EXACT` |
| `VF-EVAL-19` | `en-US` | Ghostty | `Tier2NeuralEditTagger` | `0.019` | `0.022` | `0.018..0.022` | `EXACT` |
| `VF-EVAL-20` | `en-US` | Cursor | `Tier1DeterministicAst` | `0.042` | `0.044` | `0.039..0.060` | `EXACT` |
| `VF-EVAL-21` | `zh-CN` | Kitty (`claude`) | `Tier1DeterministicAst` | `0.036` | `0.043` | `0.033..0.056` | `EXACT` |
| `VF-EVAL-22` | `en-US` | VS Code | `Tier1DeterministicAst` | `0.027` | `0.031` | `0.026..0.032` | `EXACT` |
| `VF-EVAL-23` | `zh-CN` | Apple Mail | `Tier2NeuralEditTagger` | `0.003` | `0.003` | `0.003..0.004` | `EXACT` |
| `VF-EVAL-24` | `en-US` | Notion | `Tier2NeuralEditTagger` | `0.004` | `0.004` | `0.004..0.005` | `EXACT` |
| `VF-EVAL-25` | `en-US` | Slack | `Tier2NeuralEditTagger` | `0.030` | `0.032` | `0.028..0.036` | `EXACT` |

## 7. 10,000-Event Statechart and Formal Invariant Stress (`statechart-stress`)

| Metric | Measured Result (`N = 9` Warm Trials) |
| :--- | :--- |
| Events per Trial | `10,000` `VoxOrchestrator` events + `10,000` `SimulatedHostShell` transitions (`180,000` total verified steps) |
| Formal Invariant Violations | `0` (`NoFocusSteal`, `ZeroOrphanPreedit`, `ClipboardIntegrity`, `UniversalInterruptibility`, `MicClosedWhenIdle`) |
| `VoxOrchestrator` 10k-Event Batch Latency | `39.562 ms` median (`P95 = 41.160 ms`, `38.886..41.160 ms`) |
| `VoxOrchestrator` Throughput | `252,769` events/sec (`3.956 us/event` median) |
| P99.9 Single-Step Latency | `34.83 us` (`0.035 ms`, `143x` below the `5.0 ms` `UniversalInterruptibility` ceiling) |
| `SimulatedHostShell` 10k-Step Batch Latency | `7.196 ms` median (`P95 = 8.037 ms`, `6.990..8.037 ms`) |
| Adversarial Per-Trial Event Mix | `3,333` hotkey mashes, `810` mid-polish `Esc` cancels, `810` stale `SessionId` async drops, `833` mic-disconnect rescues, `1,692` two-stage undo steps, `866` secure password-field sessions |
| Consumed Output Digest | `474,174 bytes` (`sha256 = 2fc9a2eb8c98eef75625b671da5974bc01695ac72e5c32d0800616f72446b3bd`) |
| Hardware Limiter | Single-core L1d `VecDeque` effect cascade, `HudViewModel` UAX #29 grapheme tail-slicing, and `FastPolishEngine` commits |

## 8. Reproducing All Measurements

```bash
./scripts/fetch-models.sh
./scripts/bench-vm.sh

RUSTFLAGS="-D warnings" cargo test -p voxflow-bench --release
```
