#requires -Version 5.1
# Build the two static AArch64 programs embedded by lunet-core.
# Each dist directory receives the executable and a SHA-256 of the installed bytes.
# Run it before building lunet-core for Android:
#   powershell -File scripts\lunet-guest-payloads.ps1
# Add -Release when preparing a distribution build.
[CmdletBinding()]
param([string]$LogDirectory = '', [switch]$Release)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'lunet-development.psm1') -Force
Import-Module (Join-Path $PSScriptRoot 'lunet-emulator.psm1')
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$powerShell = Join-Path $PSHOME $(if ($PSVersionTable.PSEdition -eq 'Core') { 'pwsh.exe' } else { 'powershell.exe' })
if (-not $LogDirectory) { $LogDirectory = Join-Path $repo ('target\lunet-guest-payloads\' + [guid]::NewGuid().ToString('N')) }
[void][IO.Directory]::CreateDirectory($LogDirectory)
$payloads = @(
    @{ Package = 'lunet-lsof'; Features = @(); Dist = 'crates\lunet-lsof\dist' },
    @{ Package = 'lunet-xim-bridge'; Features = @('--features', 'x11'); Dist = 'crates\lunet-xim-bridge\dist' }
)
foreach ($payload in $payloads) {
    $arguments = @('-NoLogo', '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File')
    $stdout = Join-Path $LogDirectory ($payload.Package + '.stdout.jsonl')
    $stderr = Join-Path $LogDirectory ($payload.Package + '.stderr.log')
    $arguments += @((Join-Path $PSScriptRoot 'lunet-cargo.ps1'), 'build', '--target',
        'aarch64-unknown-linux-musl', '--package', $payload.Package, '--bin', $payload.Package) +
        $payload.Features + @('--locked', '--message-format=json-render-diagnostics')
    if ($Release) { $arguments += '--release' }
    Write-Host "[Lunet] Building $($payload.Package); logs: $LogDirectory"
    $result = Invoke-LunetToolCommand $powerShell $arguments -TimeoutMilliseconds 1800000 `
        -OutputLogPath $stdout -ErrorLogPath $stderr -ForwardError -AllowFailure
    if ($result.ExitCode -ne 0) { throw "$($payload.Package) build failed with exit code $($result.ExitCode). Logs: $LogDirectory" }
    $artifact = Get-LunetCargoArtifact -CargoOutputPath $stdout -FileName $payload.Package
    if (-not $artifact) { throw "$($payload.Package) completed without its Cargo artifact. Logs: $LogDirectory" }
    $bytes = [IO.File]::ReadAllBytes($artifact)
    # ELF64 little-endian, e_machine 183 (aarch64), and no PT_INTERP is checked again by lunet-core.
    if ($bytes.Length -lt 64 -or [BitConverter]::ToString($bytes, 0, 4) -ne '7F-45-4C-46' -or [BitConverter]::ToUInt16($bytes, 18) -ne 183) {
        throw "$artifact is not an aarch64 ELF."
    }
    $dist = Join-Path $repo $payload.Dist
    [void][IO.Directory]::CreateDirectory($dist)
    $destination = Join-Path $dist $payload.Package
    [IO.File]::WriteAllBytes($destination, $bytes)
    $sha = (Get-FileHash -LiteralPath $destination -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText("$destination.sha256", "$sha`n", [Text.UTF8Encoding]::new($false))
    Write-Host "[Lunet] $($payload.Package): $($bytes.Length) bytes, sha256 $sha -> $destination"
}