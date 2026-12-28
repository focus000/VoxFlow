& {
    $ErrorActionPreference = "Stop"
    $ProgressPreference = "SilentlyContinue"
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $Repo = if ($env:VOXFLOW_REPO) { $env:VOXFLOW_REPO } else { "focus000/VoxFlow" }
    $GitHubUrl = "https://github.com/$Repo"
    $CurlExe = Join-Path $env:SystemRoot "System32\curl.exe"
    $HasCurl = Test-Path $CurlExe

    function Write-Step([string]$Message) {
        Write-Host "voxflow-install: $Message"
    }

    function Test-ReleaseTag([string]$Tag) {
        return $Tag -match '^v[0-9]+\.[0-9]+(\.[0-9]+)?([-.+][0-9A-Za-z.-]+)?$'
    }

    function Resolve-ReleaseTag {
        if ($env:VOXFLOW_VERSION) {
            $tag = $env:VOXFLOW_VERSION
            if (-not $tag.StartsWith("v")) { $tag = "v$tag" }
            if (-not (Test-ReleaseTag $tag)) {
                throw "VOXFLOW_VERSION=$($env:VOXFLOW_VERSION) is not a release tag like v0.1.3"
            }
            return $tag
        }
        $tag = ""
        if ($HasCurl) {
            $effective = & $CurlExe -fsLI -o NUL -w "%{url_effective}" "$GitHubUrl/releases/latest"
            if ($LASTEXITCODE -eq 0 -and "$effective" -match '/tag/([^/]+)$') {
                $tag = $Matches[1]
            }
        }
        if (-not (Test-ReleaseTag $tag)) {
            try {
                $release = Invoke-RestMethod -UseBasicParsing -Headers @{ "User-Agent" = "voxflow-install" } `
                    -Uri "https://api.github.com/repos/$Repo/releases/latest"
                $tag = [string]$release.tag_name
            } catch {
                $tag = ""
            }
        }
        if (-not (Test-ReleaseTag $tag)) {
            throw "cannot resolve the latest release tag of $GitHubUrl"
        }
        return $tag
    }

    function Invoke-Download([string]$Url, [string]$Destination) {
        if ($HasCurl) {
            & $CurlExe -fsSL --retry 3 --retry-delay 2 --connect-timeout 20 -o $Destination $Url
            if ($LASTEXITCODE -ne 0) { throw "download failed: $Url (curl exit $LASTEXITCODE)" }
        } else {
            Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $Destination
        }
    }

    $arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    if ($arch -ne "AMD64") {
        throw "unsupported Windows architecture $arch; VoxFlow ships x86_64 Windows builds"
    }

    $tag = Resolve-ReleaseTag
    $stageName = "voxflow-$tag-windows-x86_64"
    $zipName = "$stageName.zip"
    $baseUrl = "$GitHubUrl/releases/download/$tag"
    $work = Join-Path ([IO.Path]::GetTempPath()) ("voxflow-install-" + [Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Path $work -Force | Out-Null

    try {
        Write-Step "installing VoxFlow $tag for Windows $arch"
        $sums = Join-Path $work "SHA256SUMS.txt"
        Invoke-Download "$baseUrl/SHA256SUMS.txt" $sums

        Write-Step "downloading $zipName"
        $zip = Join-Path $work $zipName
        Invoke-Download "$baseUrl/$zipName" $zip

        $expected = $null
        foreach ($line in Get-Content $sums) {
            $parts = $line -split '\s+', 2
            if ($parts.Count -eq 2 -and ($parts[1] -eq $zipName -or $parts[1] -eq "*$zipName")) {
                $expected = $parts[0].ToLowerInvariant()
                break
            }
        }
        if (-not $expected) { throw "SHA256SUMS.txt of $tag has no entry for $zipName" }
        $actual = (Get-FileHash -Algorithm SHA256 -Path $zip).Hash.ToLowerInvariant()
        if ($actual -ne $expected) { throw "SHA-256 mismatch for $zipName (expected $expected, got $actual)" }
        Write-Step "verified SHA-256 $zipName"

        $expandDir = Join-Path $work "expanded"
        Expand-Archive -Path $zip -DestinationPath $expandDir -Force
        $installer = Join-Path $expandDir "$stageName\install-windows.ps1"
        if (-not (Test-Path $installer)) { throw "$zipName does not contain $stageName\install-windows.ps1" }

        $hostExe = (Get-Process -Id $PID).Path
        if (-not $hostExe -or -not (Test-Path $hostExe)) {
            $hostExe = Join-Path $PSHOME "powershell.exe"
        }
        $previousVersion = $env:VOXFLOW_VERSION
        $env:VOXFLOW_VERSION = $tag
        try {
            & $hostExe -NoProfile -ExecutionPolicy Bypass -File $installer
            $installerExit = $LASTEXITCODE
        } finally {
            $env:VOXFLOW_VERSION = $previousVersion
        }
        if ($installerExit -ne 0) { throw "install-windows.ps1 failed with exit code $installerExit" }

        Write-Step "VoxFlow $tag installed in $(Join-Path $env:LOCALAPPDATA 'VoxFlow\bin')"
    } finally {
        Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
    }
}
