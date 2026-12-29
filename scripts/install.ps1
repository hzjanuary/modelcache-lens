$ErrorActionPreference = "Stop"
$Version = "0.5.0"
if ([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne [System.Runtime.InteropServices.Architecture]::X64) { throw "Unsupported architecture. Build from source." }
$Asset = "modelcache-lens-cli-$Version-windows-x86_64.exe"
$Base = "https://github.com/hzjanuary/modelcache-lens/releases/download/v$Version"
$Tmp = Join-Path ([System.IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString())
$Dest = Join-Path $env:LOCALAPPDATA "ModelCacheLens\bin"
New-Item -ItemType Directory -Path $Tmp | Out-Null
try {
    curl.exe --fail --silent --show-error --location --proto '=https' "$Base/$Asset" -o "$Tmp\$Asset"
    if ($LASTEXITCODE -ne 0) { throw "Download failed" }
    curl.exe --fail --silent --show-error --location --proto '=https' "$Base/SHA256SUMS" -o "$Tmp\SHA256SUMS"
    if ($LASTEXITCODE -ne 0) { throw "Checksum download failed" }
    $Regex = '^([a-f0-9]{64})  ' + [regex]::Escape($Asset) + '$'
    $Rows = @(Get-Content "$Tmp\SHA256SUMS" | Where-Object { $_ -match $Regex })
    if ($Rows.Count -ne 1) { throw "Missing or invalid checksum" }
    $Expected = ($Rows[0] -split ' ')[0]
    if ((Get-FileHash "$Tmp\$Asset" -Algorithm SHA256).Hash.ToLowerInvariant() -ne $Expected) { throw "Checksum mismatch" }
    if ((& "$Tmp\$Asset" --version) -ne "modelcache-lens $Version" -or $LASTEXITCODE -ne 0) { throw "Unexpected CLI version" }
    New-Item -ItemType Directory -Force -Path $Dest | Out-Null
    $Target = Join-Path $Dest 'modelcache-lens.exe'
    if (Test-Path -LiteralPath $Target) { throw "Already exists: $Target. Remove or move it before reinstalling." }
    Copy-Item -LiteralPath "$Tmp\$Asset" -Destination $Target
    Write-Host "Installed $Target. Add $Dest to your user PATH if needed."
    Write-Host "Run modelcache-lens demo --tui. Uninstall by removing $Target."
} finally { Remove-Item -LiteralPath $Tmp -Recurse -Force }
