#requires -Version 5.1
[CmdletBinding()]
param([switch]$DryRun, [switch]$Headless, [string]$JdkHome = '', [string]$AndroidSdk = '',
    [string]$XkbcommonDir = '', [string]$CacheRoot = '', [string]$ArtifactRoot = '', [string]$LocalSettingsPath = '',
    [string]$DebugKeystorePath = '', [string]$SystemImage = '')
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'lunet-development.psm1') -Force
$configuration = Get-LunetDevelopmentConfiguration -JdkHome $JdkHome -AndroidSdk $AndroidSdk `
    -XkbcommonDir $XkbcommonDir -CacheRoot $CacheRoot -ArtifactRoot $ArtifactRoot -LocalSettingsPath $LocalSettingsPath -DebugKeystorePath $DebugKeystorePath -SystemImage $SystemImage
if ($DryRun) {
    Write-Host 'Lunet: build current source, install the APK, then open Android application.'
    Write-Host "Target: x86_64-linux-android; AVD: $($configuration.AvdName); port: $($configuration.Port)"
    Write-Host "System image: $($configuration.SystemImage)"
    Write-Host "JDK: $($configuration.JdkHome); Android SDK: $($configuration.AndroidSdk); cache: $($configuration.CacheRoot)"
    Write-Host "x86_64 libxkbcommon: $($configuration.XkbcommonDir)"
    Write-Host 'No build, dependency installation, emulator start, or device operation was performed.'
    exit 0
}
try {
    Invoke-LunetDevelopment -Configuration $configuration -Headless:$Headless
} catch {
    [Console]::Error.WriteLine("Lunet startup failed: $($_.Exception.Message)")
    exit 1
}
