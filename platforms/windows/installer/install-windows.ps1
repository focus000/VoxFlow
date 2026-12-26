[CmdletBinding()]
param(
    [switch]$Uninstall,
    [switch]$NoAutoStart
)

$ErrorActionPreference = "Stop"

$SourceDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$InstallRoot = Join-Path $env:LOCALAPPDATA "VoxFlow"
$BinDir = Join-Path $InstallRoot "bin"
$ExeTarget = Join-Path $BinDir "voxflow-windows.exe"
$DllTarget = Join-Path $BinDir "voxflow_tsf.dll"
$StartupDir = [Environment]::GetFolderPath("Startup")
$ShortcutPath = Join-Path $StartupDir "VoxFlow Voice Input.lnk"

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

$ExeSource = Join-Path $SourceDir "voxflow-windows.exe"
$DllSource = Join-Path $SourceDir "voxflow_tsf.dll"

if (-not (Test-Path $ExeSource) -or -not (Test-Path $DllSource)) {
    throw "Missing voxflow-windows.exe or voxflow_tsf.dll in $SourceDir"
}

Get-Process -Name "voxflow-windows" -ErrorAction SilentlyContinue | Stop-Process -Force
New-Item -ItemType Directory -Path $BinDir -Force | Out-Null

$ExeTmp = "$ExeTarget.tmp"
$DllTmp = "$DllTarget.tmp"
Copy-Item -Path $ExeSource -Destination $ExeTmp -Force
Copy-Item -Path $DllSource -Destination $DllTmp -Force
Move-Item -Path $ExeTmp -Destination $ExeTarget -Force
Move-Item -Path $DllTmp -Destination $DllTarget -Force

& $ExeTarget --register-ime
if ($LASTEXITCODE -ne 0) {
    throw "TSF COM IME registration failed with exit code $LASTEXITCODE"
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
Write-Host "VoxFlow installed to $BinDir and TSF IME registered. Hold Right Alt in any app to speak."
