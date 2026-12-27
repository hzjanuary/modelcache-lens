param([Parameter(Mandatory=$true)][string]$Installer, [Parameter(Mandatory=$true)][string]$Binary)
$ErrorActionPreference = "Stop"
$Installer = (Resolve-Path $Installer).Path
$Binary = (Resolve-Path $Binary).Path
$Work = Join-Path ([System.IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString())
$OrigLocalAppData = $env:LOCALAPPDATA
$OrigAssets = $env:MCL_TEST_ASSETS
$env:LOCALAPPDATA = Join-Path $Work 'home'
$env:MCL_TEST_ASSETS = Join-Path $Work 'assets'
New-Item -ItemType Directory -Path $env:MCL_TEST_ASSETS -Force | Out-Null
$Version = ((& $Binary --version) -split ' ')[1]
$Asset = "modelcache-lens-cli-$Version-windows-x86_64.exe"
Copy-Item -LiteralPath $Binary -Destination (Join-Path $env:MCL_TEST_ASSETS $Asset)
$Hash = (Get-FileHash (Join-Path $env:MCL_TEST_ASSETS $Asset) -Algorithm SHA256).Hash.ToLowerInvariant()
Set-Content -LiteralPath (Join-Path $env:MCL_TEST_ASSETS 'SHA256SUMS') -Value "$Hash  $Asset"
function curl.exe {
    $Url = @($args | Where-Object { $_ -like 'https://github.com/hzjanuary/modelcache-lens/releases/download/*' })[0]
    $Out = $args[([array]::IndexOf($args,'-o')+1)]
    if (-not $Url -or -not $Out) { throw "Unexpected fixture curl invocation" }
    Copy-Item -LiteralPath (Join-Path $env:MCL_TEST_ASSETS ($Url.Split('/')[-1])) -Destination $Out
    $global:LASTEXITCODE=0
}
try {
    & $Installer
    $Target = Join-Path $env:LOCALAPPDATA 'ModelCacheLens\bin\modelcache-lens.exe'
    if ((& $Target --version) -ne "modelcache-lens $Version") { throw 'Installer did not stage correct binary' }
    & $Target demo --json | Out-Null
    $Rejected = $false
    try { & $Installer } catch { if ($_.Exception.Message -match 'Already exists') { $Rejected=$true } else { throw } }
    if (-not $Rejected) { throw 'Existing binary was not rejected' }
    Remove-Item -LiteralPath $Target
    Add-Content -LiteralPath (Join-Path $env:MCL_TEST_ASSETS $Asset) -Value 'changed'
    $Rejected=$false
    try { & $Installer } catch { if ($_.Exception.Message -match 'Checksum mismatch') { $Rejected=$true } else { throw } }
    if (-not $Rejected -or (Test-Path -LiteralPath $Target)) { throw 'Corrupted payload was not rejected' }
} finally {
    $env:LOCALAPPDATA=$OrigLocalAppData
    $env:MCL_TEST_ASSETS=$OrigAssets
    Remove-Item -LiteralPath $Work -Recurse -Force
    Remove-Item Function:curl.exe
}
