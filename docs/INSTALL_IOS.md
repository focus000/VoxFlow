# VoxFlow iOS 18+ 安装与启用指南 (iOS Installation Guide)

VoxFlow iOS 采用双进程架构 (`VoxFlowKeyboardExtension` `< 24 MB` 键盘扩展 + `VoxFlowApp` 本地 16 核 Apple Neural Engine 宿主进程)，通过 App Group 下的 `256 KB` POSIX `mmap` 无锁 `SeqLock` 共享内存环 (`ipc.shm`) 与 `< 0.2 ms` Darwin 内核通知通信，全程 `0` 网络请求。

受限于 iOS 内核签名与沙盒机制，任何第三方本地语音输入法都存在 **3 个代码无法自动绕过的系统硬约束**。按以下三步一次性配置后即可在任意 App 中零配置语音输入。

## 1. 签名与单点 App Group ID 配置 (Code Signing & Single-Point App Group)

iOS 拒绝安装未签名二进制，且免费个人 Apple ID 无法注册他人名下的默认 `group.com.voxflow.shared` 容器。VoxFlow 已将全部 3 个 Target (`VoxFlowApp`、`VoxFlowKeyboardExtension`、`VoxFlowLiveActivityWidget`) 的 `.entitlements` 与 `Info.plist` (`VoxFlowAppGroup`) 收敛至同一构建变量 `VOXFLOW_APP_GROUP`，无需修改任何 Swift 源码。

### 方式 A：免 Mac / 免 Xcode 直接下载 `.ipa` 侧载 (SideStore / AltStore / Feather / Sideloadly)

1. 直接从 GitHub Release `v0.1.2` 下载预编译好的原生 `arm64` 安装包（内置 `VoxFlowApp`、`VoxFlowKeyboardExtension.appex` 与 `VoxFlowLiveActivityWidget.appex`）：
   - 直链下载：[`VoxFlow-v0.1.2-ios-arm64.ipa`](https://github.com/focus000/VoxFlow/releases/download/v0.1.2/VoxFlow-v0.1.2-ios-arm64.ipa)
2. 在 **SideStore**、**AltStore**、**Feather** 或 **Sideloadly** 中导入 `VoxFlow-v0.1.2-ios-arm64.ipa`。
3. 弹窗提示应用扩展时，务必选择 **Keep App Extensions (保留应用扩展)**。侧载工具会自动将宿主 App、键盘扩展与灵动岛组件重签至你 Apple ID 账号下的同一 App Group 容器。

### 方式 B：Xcode 16+ 源码编译与真机直装 (Mac + 数据线)

1. 编辑 `platforms/ios/project.yml` 中的两行标识（将 `<yourid>` 替换为你的唯一前缀）：

```yaml
options:
  bundleIdPrefix: com.<yourid>.voxflow
settings:
  base:
    VOXFLOW_APP_GROUP: group.com.<yourid>.voxflow.shared
```

2. 在 macOS 15+ 终端编译 `aarch64-apple-ios` Rust 静态库并生成 Xcode 工程：

```bash
rustup target add aarch64-apple-ios
brew install xcodegen
./platforms/ios/build-ios.sh
open platforms/ios/VoxFlowIOS.xcodeproj
```

3. 在 Xcode 16+ 中选中 `VoxFlowIOS` 工程，将 3 个 Target 的 **Signing & Capabilities -> Team** 设为你的 Apple ID Personal Team，连接 iPhone (iOS 18.0+, A15..A19) 按 `Cmd + R` 安装。若使用免费个人 Apple ID，需在 iPhone **设置 -> 通用 -> VPN 与设备管理** 中信任开发者证书（免费证书每 7 天续签一次，付费开发者账号有效期 1 年）。

## 2. 添加键盘并开启“允许完全访问” (Enable Keyboard & Allow Full Access)

1. 打开 iPhone **设置 -> 通用 -> 键盘 -> 键盘 -> 添加新键盘... (Settings -> General -> Keyboard -> Keyboards -> Add New Keyboard...)**，选择 **VoxFlow**。
2. 点击列表中的 **VoxFlow - VoxFlow**，打开 **允许完全访问 (Allow Full Access)** 开关并在系统确认框中点击允许。

**为什么必须开启“允许完全访问” (Kernel Sandbox Constraint)**：

- 关闭该开关时，iOS XNU 内核沙盒禁止 `UIInputViewController` 键盘扩展挂载 App Group 共享目录 (`ipc.shm` `mmap` 共享内存与 Darwin 跨进程通知均被内核拦截)，键盘进程自身又受 `< 24 MB` Jetsam 内存上限与后台麦克风禁令限制，无法直接采集音频或运行百兆级语音模型。
- VoxFlow 键盘与宿主 App 均不包含任何网络客户端代码，全程 `0` 外发数据包；`Info.plist` 中的 `RequestsOpenAccess = true` 仅用于打通本地 `ipc.shm` 共享内存通道与 Taptic Engine 触觉反馈。

## 3. 地球键切换与首次灵动岛会话唤醒 (Globe Key & Dynamic Island Session Arming)

iOS 禁止后台进程在未经用户前台交互的情况下静默开启 `AVAudioSession` 麦克风采集。

1. 在任意 App 的输入框中长按左下角 **地球键 (Globe)**，切换至 **VoxFlow** 键盘。
2. **冷启动单次唤醒**：设备重启或宿主进程被系统回收后的首次使用，轻点键盘顶部 `44 pt` **Voice Bar (语音栏)** 一次。系统会短暂切至 `VoxFlowApp`（`< 1 s`）完成麦克风授权、预热 CoreML ANE 并挂起 **灵动岛实时活动 (Dynamic Island Live Activity)**，随后自动跳回原输入 App。
3. 会话就绪后，无需离开当前 App 即可随时语音输入：
   - **按住说话 (Push-to-Talk, `>= 220 ms`)**：按住顶部语音胶囊实时上屏行内预览文本，松手在 `< 120 ms` 内完成去口癖、自我纠错与场景化润色。
   - **轻点说话 (Toggle-to-Talk, `< 220 ms`)**：轻点一次开始录音，再次轻点结束并上屏。
   - **上滑锁定免提 (Hands-Free Lock)**：按住胶囊向上滑动 `28 pt` 锁定连续听写。
   - **两段式撤销 (Two-Stage Undo, `<= 4 s`)**：上屏后 `4 s` 内轻点 `Undo` 第一次退回未润色原词 (`polished -> raw`)，第二次清空本次输入 (`raw -> empty`)。

## 常见问题排查 (Troubleshooting)

- **键盘顶部提示无法连接共享容器 (`App Group container unavailable`)**：检查 3 个 Target 的 `VOXFLOW_APP_GROUP` 是否完全一致，以及 **设置 -> 通用 -> 键盘 -> 键盘 -> VoxFlow** 中是否已打开 **允许完全访问**。
- **iPhone 14 Pro / iPhone 15 (A16 Bionic) 模型加载**：`HardwareErrataDetector` 会自动识别 `iPhone15,2`、`iPhone15,3`、`iPhone16,1`、`iPhone16,2` 并切换至 FP16/LUT6 编码器权重以规避 Apple A16 CoreML 线性 INT8 规划器缺陷 (`FluidAudio #828`)，无需手动设置。
