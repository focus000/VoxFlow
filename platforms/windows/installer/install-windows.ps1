[CmdletBinding()]
param(
    [switch]$Uninstall,
    [switch]$NoAutoStart,
    [switch]$SkipModels,
    [string]$Version
)

$ErrorActionPreference = "Stop"

$SourceDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$InstallRoot = Join-Path $env:LOCALAPPDATA "VoxFlow"
$BinDir = Join-Path $InstallRoot "bin"
$ModelsDir = Join-Path $InstallRoot "models"
$ExeTarget = Join-Path $BinDir "voxflow-windows.exe"
$DllTarget = Join-Path $BinDir "voxflow_tsf.dll"
$StartupDir = [Environment]::GetFolderPath("Startup")
$ShortcutPath = Join-Path $StartupDir "VoxFlow Voice Input.lnk"

$Repo = if ($env:VOXFLOW_GITHUB_REPO) { $env:VOXFLOW_GITHUB_REPO } else { "focus000/VoxFlow" }

function Resolve-LatestReleaseTag {
    $tag = ""
    $curlExe = Join-Path $env:SystemRoot "System32\curl.exe"
    if (Test-Path $curlExe) {
        $effective = & $curlExe -fsLI -o NUL -w "%{url_effective}" "https://github.com/$Repo/releases/latest"
        if ($LASTEXITCODE -eq 0 -and "$effective" -match '/tag/([^/]+)$') {
            $tag = $Matches[1]
        }
    }
    if ($tag -notmatch '^v[0-9]+\.[0-9]+') {
        try {
            $release = Invoke-RestMethod -UseBasicParsing -Headers @{ "User-Agent" = "voxflow-install" } `
                -Uri "https://api.github.com/repos/$Repo/releases/latest"
            $tag = [string]$release.tag_name
        } catch {
            $tag = ""
        }
    }
    if ($tag -notmatch '^v[0-9]+\.[0-9]+') {
        throw "Cannot resolve the latest release tag of $Repo; pass -Version vX.Y.Z"
    }
    return $tag
}

if (-not $Version -and $env:VOXFLOW_VERSION) {
    $Version = $env:VOXFLOW_VERSION
}
$VersionFile = Join-Path $SourceDir "VERSION"
if (-not $Version -and (Test-Path $VersionFile)) {
    $Version = (Get-Content -Raw $VersionFile).Trim()
}
if (-not $Version -and -not $Uninstall) {
    $Version = Resolve-LatestReleaseTag
}
if ($Version -and -not $Version.StartsWith("v")) {
    $Version = "v$Version"
}

$ModelsBundleName = "voxflow-models-ncnn-$Version.tar.gz"
$ModelsReleaseUrlDefault = "https://github.com/$Repo/releases/download/$Version/$ModelsBundleName"
$ModelsReleaseUrl = if ($env:VOXFLOW_MODELS_URL) { $env:VOXFLOW_MODELS_URL } else { $ModelsReleaseUrlDefault }
$ModelsReleaseSha256 = if ($env:VOXFLOW_MODELS_SHA256) { $env:VOXFLOW_MODELS_SHA256 } else { "" }

$RequiredModelHashes = [ordered]@{
    "silero-vad/silero.ncnn.param"                                 = "63f6ae6da5fd9a7667bd0ae545bdea9ede7ac8d64862cea4c7358283da31ae69"
    "silero-vad/silero.ncnn.bin"                                   = "f5e25dca6a759781caf9922cffffdb3124655a951237d1928d93224433cbd8ee"
    "sense-voice-int8/model.ncnn.param"                            = "5360612cabac83b51426b036bf93aa5806e0d5ec15de20b57ae024e7b6a25bb7"
    "sense-voice-int8/model.ncnn.bin"                              = "e3f4f1059cfb94785cea3cff45a5119d02505ed0159ec23232c0be77de9023d0"
    "sense-voice-int8/tokens.txt"                                  = "f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc"
    "streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.param"  = "8025162b7d5042a4b06f3794fcd6bda7533eec65ce50533df7d8b0d91ff70887"
    "streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.bin"    = "0d3678d99dbb821d127511552c5c8451319a24469c5e5fbd9da1f7084254240f"
    "streaming-zipformer-small/decoder_jit_trace-pnnx.ncnn.param"  = "cb88f5894978fd3e85369d2f8ea55621809fceb2b5158243fb0cd025eb4f1aaf"
    "streaming-zipformer-small/decoder_jit_trace-pnnx.ncnn.bin"    = "4d1bb6ff7176907da2d19f451ba5ac13d72b56c675c8c41abd6e2f35e99bd435"
    "streaming-zipformer-small/joiner_jit_trace-pnnx.ncnn.param"   = "75f733e68e479904181fdcf48a6a717b2b0fecbd364413e73bd44f25828922ce"
    "streaming-zipformer-small/joiner_jit_trace-pnnx.ncnn.bin"     = "2ee60ac939e61494ef3cacf2768e0d786ed7461e636664f078dd6829877b6377"
    "streaming-zipformer-small/tokens.txt"                         = "a8e0e4ec53810e433789b54a5c0134a7eaa2ffca595a6334d54c00da858841d3"
    "qwen3-0.6b-int8/model.json"                                   = "33e433565ba3fb4982c8bf854e64f62952a6193ce94c26154f82bc1ae1ed6ee5"
    "qwen3-0.6b-int8/vocab.txt"                                    = "36c3749fd3c87e2402f612459b45ae4e6ce5488a3ecde47a8a3ea3ed3d5dda5a"
    "qwen3-0.6b-int8/merges.txt"                                   = "599bab54075088774b1733fde865d5bd747cbcc7a547c5bc12610e874e26f5e3"
    "qwen3-0.6b-int8/qwen3_embed_token.ncnn.param"                 = "f8d8741ea4dec2e2e0a43dcbd0d9993cfa59d2a729bbabeb75bba9101f8a91ab"
    "qwen3-0.6b-int8/qwen3_embed_token.ncnn.bin"                   = "297c38d88b9a0196016090f18ac0b84b8975566233bdafc2f610048d8c64cb5b"
    "qwen3-0.6b-int8/qwen3_proj_out.ncnn.param"                    = "f541d86b9c837bc2718edfacca1ae5e21607f8bf5fdf0f20612386654cb86ca8"
    "qwen3-0.6b-int8/qwen3_decoder.ncnn.param"                     = "c71fac81c6afc3250cd88611dd2ab6c1aabe60a015a086a634b0f9ff0cd6b22d"
    "qwen3-0.6b-int8/qwen3_decoder.ncnn.bin"                       = "d625e72d8d4bc2d0557e3f96ccc85720e31b44a3cd78b74d01041e5492fd4c54"
}

if ($Uninstall) {
    Get-Process -Name "voxflow-windows" -ErrorAction SilentlyContinue | Stop-Process -Force
    if (Test-Path $ExeTarget) {
        & $ExeTarget --unregister-ime | Out-Null
    }
    if (Test-Path $ShortcutPath) {
        Remove-Item -Path $ShortcutPath -Force
    }
    Write-Host "VoxFlow TSF IME unregistered and startup shortcut removed."
    exit 0
}

function Test-ModelsDirComplete {
    param([string]$Root)
    if (-not (Test-Path $Root)) {
        return $false
    }
    foreach ($rel in $RequiredModelHashes.Keys) {
        $p = Join-Path $Root ($rel -replace '/', '\')
        if (-not (Test-Path $p)) {
            return $false
        }
        if ((Get-Item $p).Length -le 0) {
            return $false
        }
    }
    return $true
}

function Assert-ModelsDirSha256 {
    param([string]$Root)
    foreach ($rel in $RequiredModelHashes.Keys) {
        $expected = $RequiredModelHashes[$rel].ToLowerInvariant()
        $p = Join-Path $Root ($rel -replace '/', '\')
        if (-not (Test-Path $p)) {
            throw "Missing model file: $p"
        }
        $actual = (Get-FileHash -Path $p -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $expected) {
            throw "SHA-256 mismatch on $rel (expected $expected, got $actual)"
        }
    }
}

function Invoke-FileDownload {
    param(
        [string]$Url,
        [string]$Destination
    )
    $parent = Split-Path -Parent $Destination
    if ($parent -and -not (Test-Path $parent)) {
        New-Item -ItemType Directory -Path $parent -Force | Out-Null
    }
    $curlExe = Join-Path $env:SystemRoot "System32\curl.exe"
    if (Test-Path $curlExe) {
        & $curlExe -fL --retry 3 --retry-delay 2 --connect-timeout 20 -o $Destination $Url
        if ($LASTEXITCODE -ne 0) {
            throw "curl.exe failed downloading $Url (exit $LASTEXITCODE)"
        }
    } else {
        $prevProgress = $ProgressPreference
        try {
            $ProgressPreference = "SilentlyContinue"
            Invoke-WebRequest -Uri $Url -OutFile $Destination -UseBasicParsing
        } finally {
            $ProgressPreference = $prevProgress
        }
    }
}

function Get-ReleaseModelsSha256 {
    if ($ModelsReleaseSha256 -or ($ModelsReleaseUrl -ne $ModelsReleaseUrlDefault)) {
        return $ModelsReleaseSha256
    }
    $sumsTmp = Join-Path ([IO.Path]::GetTempPath()) ("voxflow-sums-" + [Guid]::NewGuid().ToString("N") + ".txt")
    try {
        Invoke-FileDownload -Url "https://github.com/$Repo/releases/download/$Version/SHA256SUMS.txt" -Destination $sumsTmp
        foreach ($line in Get-Content $sumsTmp) {
            $parts = $line -split '\s+', 2
            if ($parts.Count -eq 2 -and ($parts[1] -eq $ModelsBundleName -or $parts[1] -eq "*$ModelsBundleName")) {
                return $parts[0]
            }
        }
    } catch {
        return ""
    } finally {
        if (Test-Path $sumsTmp) { Remove-Item -Force $sumsTmp }
    }
    return ""
}

function Expand-ReleaseModelsTarball {
    param(
        [string]$Tarball,
        [string]$StageDir,
        [string]$ExpectedSha256 = ""
    )
    if ($ExpectedSha256) {
        $gotSha = (Get-FileHash -Path $Tarball -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($gotSha -ne $ExpectedSha256.ToLowerInvariant()) {
            throw "Release model bundle SHA-256 mismatch (expected $ExpectedSha256, got $gotSha)"
        }
    }
    $rawDir = "$StageDir.raw"
    if (Test-Path $rawDir) { Remove-Item -Recurse -Force $rawDir }
    if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
    New-Item -ItemType Directory -Path $rawDir -Force | Out-Null

    & tar.exe -xzf $Tarball -C $rawDir
    if ($LASTEXITCODE -ne 0) {
        throw "tar.exe failed unpacking $Tarball"
    }

    $nestedModels = Join-Path $rawDir "models"
    if (Test-Path (Join-Path $nestedModels "silero-vad")) {
        Move-Item -Path $nestedModels -Destination $StageDir
        Remove-Item -Recurse -Force $rawDir
    } else {
        Move-Item -Path $rawDir -Destination $StageDir
    }
    Assert-ModelsDirSha256 -Root $StageDir
}

function Install-UpstreamModelsFallback {
    param([string]$StageDir)
    $dlTmp = "$StageDir.dl"
    if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
    if (Test-Path $dlTmp) { Remove-Item -Recurse -Force $dlTmp }
    New-Item -ItemType Directory -Path $dlTmp -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $StageDir "silero-vad") -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $StageDir "sense-voice-int8") -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $StageDir "streaming-zipformer-small") -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $StageDir "qwen3-0.6b-int8") -Force | Out-Null

    Write-Host "Fetching quantized ncnn models from upstream sherpa-ncnn, HuggingFace, and ncnn modelzoo mirrors..."
    $sileroTar = Join-Path $dlTmp "silero.tar.bz2"
    Invoke-FileDownload -Url "https://github.com/k2-fsa/sherpa-ncnn/releases/download/models/sherpa-ncnn-silero-vad.tar.bz2" -Destination $sileroTar
    & tar.exe -xjf $sileroTar --strip-components=1 -C (Join-Path $StageDir "silero-vad")
    if ($LASTEXITCODE -ne 0) { throw "tar.exe failed unpacking silero.tar.bz2" }

    $svTar = Join-Path $dlTmp "sense-voice.tar.bz2"
    Invoke-FileDownload -Url "https://github.com/k2-fsa/sherpa-ncnn/releases/download/asr-models/sherpa-ncnn-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17.tar.bz2" -Destination $svTar
    & tar.exe -xjf $svTar --strip-components=1 -C (Join-Path $StageDir "sense-voice-int8")
    if ($LASTEXITCODE -ne 0) { throw "tar.exe failed unpacking sense-voice.tar.bz2" }
    $svTestWavs = Join-Path $StageDir "sense-voice-int8\test_wavs"
    if (Test-Path $svTestWavs) {
        Remove-Item -Recurse -Force $svTestWavs
    }

    $zfBase = "https://huggingface.co/csukuangfj/sherpa-ncnn-streaming-zipformer-small-bilingual-zh-en-2023-02-16/resolve/main"
    $zfFiles = @(
        "encoder_jit_trace-pnnx.ncnn.param",
        "encoder_jit_trace-pnnx.ncnn.bin",
        "decoder_jit_trace-pnnx.ncnn.param",
        "decoder_jit_trace-pnnx.ncnn.bin",
        "joiner_jit_trace-pnnx.ncnn.param",
        "joiner_jit_trace-pnnx.ncnn.bin",
        "tokens.txt"
    )
    foreach ($f in $zfFiles) {
        Invoke-FileDownload -Url "$zfBase/$f" -Destination (Join-Path $StageDir "streaming-zipformer-small\$f")
    }

    $qwenBase = "https://mirrors.sdu.edu.cn/ncnn_modelzoo/qwen3_0.6b_int8"
    $qwenFiles = @(
        "model.json",
        "vocab.txt",
        "merges.txt",
        "qwen3_embed_token.ncnn.param",
        "qwen3_embed_token.ncnn.bin",
        "qwen3_proj_out.ncnn.param",
        "qwen3_decoder.ncnn.param",
        "qwen3_decoder.ncnn.bin"
    )
    foreach ($f in $qwenFiles) {
        Invoke-FileDownload -Url "$qwenBase/$f" -Destination (Join-Path $StageDir "qwen3-0.6b-int8\$f")
    }

    Remove-Item -Recurse -Force $dlTmp
    Assert-ModelsDirSha256 -Root $StageDir
}

function Resolve-BinaryPair {
    $candidates = @(
        @{
            Exe = Join-Path $SourceDir "voxflow-windows.exe"
            Dll = Join-Path $SourceDir "voxflow_tsf.dll"
        },
        @{
            Exe = Join-Path $SourceDir "..\dist\voxflow-windows.exe"
            Dll = Join-Path $SourceDir "..\dist\voxflow_tsf.dll"
        }
    )

    $repoRoot = Resolve-Path (Join-Path $SourceDir "..\..\..") -ErrorAction SilentlyContinue
    if ($repoRoot) {
        $repoPath = $repoRoot.Path
        $candidates += @{
            Exe = Join-Path $repoPath "platforms\windows\dist\voxflow-windows.exe"
            Dll = Join-Path $repoPath "platforms\windows\dist\voxflow_tsf.dll"
        }
        $candidates += @{
            Exe = Join-Path $repoPath "target\release\voxflow-windows.exe"
            Dll = Join-Path $repoPath "target\tsf-cmake-build\voxflow_tsf.dll"
        }
        $candidates += @{
            Exe = Join-Path $repoPath "target\x86_64-pc-windows-gnu\release\voxflow-windows.exe"
            Dll = Join-Path $repoPath "target\tsf-cmake-build\voxflow_tsf.dll"
        }
    }

    foreach ($pair in $candidates) {
        if ((Test-Path $pair.Exe) -and (Test-Path $pair.Dll)) {
            return $pair
        }
    }

    if ($repoRoot -and (Test-Path (Join-Path $repoRoot.Path "Cargo.toml"))) {
        $repoPath = $repoRoot.Path
        $tsfSrc = Join-Path $repoPath "platforms\windows\voxflow-tsf-ime"
        $tsfBuild = Join-Path $repoPath "target\tsf-cmake-build"
        $winManifest = Join-Path $repoPath "platforms\windows\voxflow-win-app\Cargo.toml"

        & cmake -S $tsfSrc -B $tsfBuild -DCMAKE_BUILD_TYPE=MinSizeRel
        if ($LASTEXITCODE -ne 0) { throw "cmake configure failed for voxflow-tsf-ime" }
        & cmake --build $tsfBuild --config MinSizeRel
        if ($LASTEXITCODE -ne 0) { throw "cmake build failed for voxflow-tsf-ime" }

        & cargo build --manifest-path $winManifest --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed for voxflow-win-app" }

        $builtDll = if (Test-Path (Join-Path $tsfBuild "MinSizeRel\voxflow_tsf.dll")) {
            Join-Path $tsfBuild "MinSizeRel\voxflow_tsf.dll"
        } else {
            Join-Path $tsfBuild "voxflow_tsf.dll"
        }
        $builtExe = Join-Path $repoPath "platforms\windows\voxflow-win-app\target\release\voxflow-windows.exe"
        if (-not (Test-Path $builtExe)) {
            $builtExe = Join-Path $repoPath "target\release\voxflow-windows.exe"
        }
        if ((Test-Path $builtExe) -and (Test-Path $builtDll)) {
            return @{ Exe = $builtExe; Dll = $builtDll }
        }
    }

    throw "Missing voxflow-windows.exe or voxflow_tsf.dll in $SourceDir"
}

function Install-FileAtomic {
    param(
        [string]$Source,
        [string]$Target
    )
    $tmp = "$Target.tmp"
    Copy-Item -Path $Source -Destination $tmp -Force
    try {
        Move-Item -Path $tmp -Destination $Target -Force
    } catch {
        # Windows refuses to overwrite a DLL image mapped by running TSF hosts but permits renaming it.
        Move-Item -Path $Target -Destination "$Target.old.$PID" -Force
        Move-Item -Path $tmp -Destination $Target -Force
    }
}

function Invoke-ImeRegistration {
    param([string]$Verb)
    $proc = Start-Process -FilePath $ExeTarget -ArgumentList $Verb -WorkingDirectory $BinDir -Wait -PassThru
    return $proc.ExitCode
}

$BinaryPair = Resolve-BinaryPair
$ExeSource = $BinaryPair.Exe
$DllSource = $BinaryPair.Dll

Get-Process -Name "voxflow-windows" -ErrorAction SilentlyContinue | Stop-Process -Force
New-Item -ItemType Directory -Path $BinDir -Force | Out-Null
Get-ChildItem -Path $BinDir -Filter "*.old.*" -ErrorAction SilentlyContinue |
    Remove-Item -Force -ErrorAction SilentlyContinue

Install-FileAtomic -Source $ExeSource -Target $ExeTarget
Install-FileAtomic -Source $DllSource -Target $DllTarget

if (-not $SkipModels -and -not (Test-ModelsDirComplete -Root $ModelsDir)) {
    New-Item -ItemType Directory -Path $InstallRoot -Force | Out-Null
    $stageDir = "$ModelsDir.tmp.$PID"
    $dlTar = "$stageDir.tar.gz"
    try {
        $localModelsAdj = Join-Path $SourceDir "models"
        $repoModels = Join-Path $SourceDir "..\..\..\models"
        $localTarAdj = Join-Path $SourceDir $ModelsBundleName
        $localTarParent = Join-Path $SourceDir "..\$ModelsBundleName"

        if (Test-ModelsDirComplete -Root $localModelsAdj) {
            Copy-Item -Path $localModelsAdj -Destination $stageDir -Recurse -Force
            Assert-ModelsDirSha256 -Root $stageDir
        } elseif (Test-ModelsDirComplete -Root $repoModels) {
            Copy-Item -Path $repoModels -Destination $stageDir -Recurse -Force
            $extraWavs = Join-Path $stageDir "sense-voice-int8\test_wavs"
            if (Test-Path $extraWavs) { Remove-Item -Recurse -Force $extraWavs }
            $topTestWavs = Join-Path $stageDir "test-wavs"
            if (Test-Path $topTestWavs) { Remove-Item -Recurse -Force $topTestWavs }
            Assert-ModelsDirSha256 -Root $stageDir
        } elseif (Test-Path $localTarAdj) {
            Expand-ReleaseModelsTarball -Tarball $localTarAdj -StageDir $stageDir
        } elseif (Test-Path $localTarParent) {
            Expand-ReleaseModelsTarball -Tarball $localTarParent -StageDir $stageDir
        } else {
            Write-Host "Downloading VoxFlow $Version quantized ncnn model bundle to $ModelsDir..."
            $expectedSha = Get-ReleaseModelsSha256
            try {
                Invoke-FileDownload -Url $ModelsReleaseUrl -Destination $dlTar
                Expand-ReleaseModelsTarball -Tarball $dlTar -StageDir $stageDir -ExpectedSha256 $expectedSha
            } catch {
                if (Test-Path $dlTar) { Remove-Item -Force $dlTar }
                Install-UpstreamModelsFallback -StageDir $stageDir
            }
        }

        if (Test-Path $ModelsDir) {
            Remove-Item -Recurse -Force $ModelsDir
        }
        Move-Item -Path $stageDir -Destination $ModelsDir
    } finally {
        foreach ($cleanup in @($stageDir, "$stageDir.raw", "$stageDir.dl", $dlTar)) {
            if (Test-Path $cleanup) {
                Remove-Item -Recurse -Force $cleanup -ErrorAction SilentlyContinue
            }
        }
    }
}

$registerExit = Invoke-ImeRegistration -Verb "--register-ime"
if ($registerExit -ne 0) {
    throw "TSF COM IME registration failed with exit code $registerExit"
}

if (-not $NoAutoStart) {
    $WshShell = New-Object -ComObject WScript.Shell
    $Shortcut = $WshShell.CreateShortcut($ShortcutPath)
    $Shortcut.TargetPath = $ExeTarget
    $Shortcut.WorkingDirectory = $BinDir
    $Shortcut.Description = "VoxFlow Local Zero-Config Voice Input Method"
    $Shortcut.Save()
}

Start-Process -FilePath $ExeTarget -WorkingDirectory $BinDir
Write-Host "VoxFlow $Version installed to $BinDir (models: $ModelsDir) and TSF IME registered. Hold Right Alt in any app to speak."
