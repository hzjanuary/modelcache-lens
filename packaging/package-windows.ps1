# Build an unsigned Windows x64 MSI with WiX Toolset 3.14.
# -SmokeTest installs and uninstalls solely on a clean GitHub-hosted runner.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version,
    [Parameter(Mandatory)][string]$Binary,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [string]$LicensePath = (Join-Path $PSScriptRoot '..\LICENSE'),
    [switch]$SmokeTest
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if (-not [Environment]::Is64BitOperatingSystem -or -not [Environment]::Is64BitProcess) {
    throw 'The Windows x64 installer requires a 64-bit Windows process and host.'
}
$parts = $Version.Split('.') | ForEach-Object { [int]$_ }
if ($parts[0] -gt 255 -or $parts[1] -gt 255 -or $parts[2] -gt 65535) {
    throw "Version $Version is outside the Windows Installer version range."
}
if ($SmokeTest -and ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted')) {
    throw 'Smoke installation is limited to clean GitHub Actions runners.'
}
$binaryPath = (Resolve-Path -LiteralPath $Binary).Path
$license = (Resolve-Path -LiteralPath $LicensePath).Path

# Resolve only the existing WiX 3 binaries, never download software here.
$wixBin = $null
if ($env:WIX) {
    $candidate = Join-Path $env:WIX 'bin'
    if ((Test-Path -LiteralPath (Join-Path $candidate 'candle.exe')) -and
        (Test-Path -LiteralPath (Join-Path $candidate 'light.exe'))) {
        $wixBin = $candidate
    }
}
if (-not $wixBin) {
    $cmd = Get-Command candle.exe -CommandType Application -ErrorAction SilentlyContinue
    if ($cmd) { $wixBin = Split-Path -Parent $cmd.Source }
}
if (-not $wixBin) {
    $candidate = Join-Path ${env:ProgramFiles(x86)} 'WiX Toolset v3.14\bin'
    if ((Test-Path -LiteralPath (Join-Path $candidate 'candle.exe')) -and
        (Test-Path -LiteralPath (Join-Path $candidate 'light.exe'))) {
        $wixBin = $candidate
    }
}
if (-not $wixBin -or -not (Test-Path -LiteralPath (Join-Path $wixBin 'light.exe'))) {
    throw 'WiX Toolset 3.14 (candle.exe and light.exe) is required.'
}

$outDir = (New-Item -ItemType Directory -Path $OutputDirectory -Force).FullName
$msi = Join-Path $outDir "modelcache-lens-$Version-windows-x86_64.msi"
$stage = Join-Path $env:TEMP ("mcl-msi-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $stage | Out-Null
$compileStage = (Resolve-Path -LiteralPath $stage).Path
try {
    Copy-Item -LiteralPath $binaryPath -Destination (Join-Path $stage 'modelcache-lens.exe')
    Copy-Item -LiteralPath $license -Destination (Join-Path $stage 'LICENSE.txt')

    # Fixed upgrade and component IDs. A new ProductCode is generated for each
    # build, and three-part versions are used throughout so upgrades are safe.
    $wxs = @'
<?xml version="1.0" encoding="UTF-8"?>
<Wix xmlns="http://schemas.microsoft.com/wix/2006/wi">
  <Product Id="*" Name="ModelCache Lens" Language="1033"
           Version="$(var.ProductVersion)" Manufacturer="ModelCache Lens"
           UpgradeCode="{1D234B28-C999-42D1-AC76-73757A95555B}">
    <Package InstallerVersion="500" Compressed="yes" InstallScope="perMachine" />
    <MajorUpgrade AllowSameVersionUpgrades="yes"
      DowngradeErrorMessage="A newer version of ModelCache Lens is already installed." />
    <MediaTemplate EmbedCab="yes" />
    <Property Id="ARPURLINFOABOUT" Value="https://github.com/hzjanuary/modelcache-lens" />
    <Directory Id="TARGETDIR" Name="SourceDir">
      <Directory Id="ProgramFiles64Folder">
        <Directory Id="INSTALLFOLDER" Name="ModelCache Lens">
          <Component Id="Cli" Guid="{5C05A4D4-D4D4-4DB3-9CC5-78F24DCE7063}" Win64="yes">
            <File Id="ModelCacheLensExe" Source="modelcache-lens.exe" KeyPath="yes" />
            <Environment Id="AddCliPath" Name="PATH" Value="[INSTALLFOLDER]"
              Action="set" Part="last" System="yes" Permanent="no" Separator=";" />
          </Component>
          <Component Id="License" Guid="{9BD11C64-554A-44B7-9DF4-8E7846E1A32A}" Win64="yes">
            <File Id="LicenseTxt" Source="LICENSE.txt" KeyPath="yes" />
          </Component>
        </Directory>
      </Directory>
    </Directory>
    <Feature Id="Complete" Title="ModelCache Lens CLI" Level="1">
      <ComponentRef Id="Cli" />
      <ComponentRef Id="License" />
    </Feature>
  </Product>
</Wix>
'@
    $wxsPath = Join-Path $stage 'modelcache-lens.wxs'
    [IO.File]::WriteAllText($wxsPath, $wxs, [Text.UTF8Encoding]::new($false))
    $wixobj = Join-Path $stage 'modelcache-lens.wixobj'
    & (Join-Path $wixBin 'candle.exe') '-nologo' '-arch' 'x64' "-dProductVersion=$Version" '-out' $wixobj $wxsPath
    if ($LASTEXITCODE -ne 0) { throw "candle.exe failed with exit code $LASTEXITCODE." }
    # Include WiX standard validation; do not suppress ICE checks.
    & (Join-Path $wixBin 'light.exe') '-nologo' '-spdb' '-b' $stage '-out' $msi $wixobj
    if ($LASTEXITCODE -ne 0) { throw "light.exe failed with exit code $LASTEXITCODE." }
    if (-not (Test-Path -LiteralPath $msi -PathType Leaf)) { throw 'MSI output missing.' }

    if ($SmokeTest) {
        $installDir = Join-Path $env:ProgramFiles 'ModelCache Lens'
        $installedExe = Join-Path $installDir 'modelcache-lens.exe'
        $originalProcessPath = $env:Path

        function Get-PathEntries([string]$Value) {
            @($Value.Split(';') |
                Where-Object { -not [string]::IsNullOrWhiteSpace($_) } |
                ForEach-Object { $_.Trim().Trim('"').TrimEnd('\').ToLowerInvariant() })
        }
        $expected = $installDir.TrimEnd('\').ToLowerInvariant()
        $machineBefore = [Environment]::GetEnvironmentVariable('Path', 'Machine')
        $entriesBefore = @(Get-PathEntries $machineBefore)
        if ((Test-Path -LiteralPath $installDir) -or ($entriesBefore -contains $expected)) {
            throw "Smoke test requires a clean runner; existing ModelCache Lens install found."
        }
        $msiexec = Join-Path $env:SystemRoot 'System32\msiexec.exe'
        $installLog = Join-Path $stage 'install.log'
        $uninstallLog = Join-Path $stage 'uninstall.log'
        $installed = $false
        try {
            $p = Start-Process -FilePath $msiexec -ArgumentList "/i `"$msi`" /qn /norestart /L*v `"$installLog`"" -Wait -PassThru -WindowStyle Hidden
            if ($p.ExitCode -ne 0) {
                if (Test-Path -LiteralPath $installLog) { Get-Content -LiteralPath $installLog -Tail 100 | Write-Host }
                throw "Install failed with msiexec exit code $($p.ExitCode)."
            }
            $installed = $true
            if (-not (Test-Path -LiteralPath $installedExe -PathType Leaf)) { throw 'Installed CLI not found.' }
            if (-not (Test-Path -LiteralPath (Join-Path $installDir 'LICENSE.txt') -PathType Leaf)) {
                throw 'Installed license missing.'
            }
            if ((Get-FileHash -Algorithm SHA256 -LiteralPath $installedExe).Hash -ne
                (Get-FileHash -Algorithm SHA256 -LiteralPath $binaryPath).Hash) {
                throw 'Installed executable differs from the input binary.'
            }
            $machineAfter = [Environment]::GetEnvironmentVariable('Path', 'Machine')
            $entriesAfter = @(Get-PathEntries $machineAfter)
            if (@($entriesAfter | Where-Object { $_ -eq $expected }).Count -ne 1) {
                throw 'Installer did not append exactly one CLI directory to machine PATH.'
            }
            foreach ($entry in $entriesBefore) {
                if ($entriesAfter -notcontains $entry) { throw "Installer removed unrelated PATH entry: $entry" }
            }
            # Current CI process predates installation; reload PATH from registry.
            $env:Path = "$machineAfter;" + [Environment]::GetEnvironmentVariable('Path', 'User')
            $command = Get-Command modelcache-lens.exe -CommandType Application
            if ($command.Source -ne $installedExe) { throw "CLI resolves to unintended path: $($command.Source)" }
            $versionOutput = (& modelcache-lens.exe --version | Out-String).Trim()
            if ($LASTEXITCODE -ne 0 -or $versionOutput -ne "modelcache-lens $Version") {
                throw "Version smoke check failed: $versionOutput"
            }
            # Help is independent of any actual cache contents. The in-process
            # synthetic demo verifies the CLI starts and runs its real command.
            & modelcache-lens.exe demo | Out-Null
            if ($LASTEXITCODE -ne 0) { throw 'Synthetic demo smoke test failed.' }
            & python (Join-Path $PSScriptRoot 'smoke-release.py') $installedExe $Version
            if ($LASTEXITCODE -ne 0) { throw 'Installed CLI comparison/accounting smoke test failed.' }
            Write-Host "Install, hash, PATH, version, and synthetic demo verified."
        } finally {
            $env:Path = $originalProcessPath
            if ($installed) {
                $p = Start-Process -FilePath $msiexec -ArgumentList "/x `"$msi`" /qn /norestart /L*v `"$uninstallLog`"" -Wait -PassThru -WindowStyle Hidden
                if ($p.ExitCode -ne 0) {
                    if (Test-Path -LiteralPath $uninstallLog) { Get-Content -LiteralPath $uninstallLog -Tail 100 | Write-Host }
                    throw "Uninstall failed with msiexec exit code $($p.ExitCode)."
                }
                if (Test-Path -LiteralPath $installedExe) { throw 'CLI remained after uninstall.' }
                $entriesFinal = @(Get-PathEntries ([Environment]::GetEnvironmentVariable('Path', 'Machine')))
                if ($entriesFinal -contains $expected) { throw 'CLI PATH entry remained after uninstall.' }
                foreach ($entry in $entriesBefore) {
                    if ($entriesFinal -notcontains $entry) { throw "Uninstall removed unrelated PATH entry: $entry" }
                }
                Write-Host 'Uninstall and PATH preservation verified.'
            }
        }
    }
    Write-Host "Created unsigned Windows MSI: $msi"
} finally {
    # Delete only the exact staging directory created by this invocation.
    if ((Test-Path -LiteralPath $compileStage -PathType Container) -and
        ((Split-Path -Parent $compileStage) -eq (Resolve-Path -LiteralPath $env:TEMP).Path) -and
        ((Split-Path -Leaf $compileStage) -match '^mcl-msi-[0-9a-f]{32}$')) {
        Remove-Item -LiteralPath $compileStage -Recurse -Force
    }
}
