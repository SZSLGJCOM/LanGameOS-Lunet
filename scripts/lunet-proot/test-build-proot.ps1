# Run without -OutDir to check the pinned inputs and notices in either source tree.
# With -OutDir, verify the actual binaries and the source bundle used to build them.
param([string] $OutDir = '')
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$repo = (Resolve-Path (Join-Path $here '..\..')).Path
$script = [IO.File]::ReadAllText((Join-Path $here 'build-proot.ps1'))
$notice = [IO.File]::ReadAllText((Join-Path $repo 'apps\lunet\licenses\proot-talloc-SOURCES.md'))
$failures = [Collections.Generic.List[string]]::new()
function Check([bool] $ok, [string] $what) { if (-not $ok) { $failures.Add($what) } }

$pins = [regex]::Matches($script, "'([0-9a-f]{64})'") | ForEach-Object { $_.Groups[1].Value }
Check ($pins.Count -eq 2) "expected 2 pinned sha256 values, found $($pins.Count)"
foreach ($p in $pins) {
    Check $notice.Contains($p) "licenses notice lacks pin $p"
}
foreach ($m in [regex]::Matches($notice, '\]\(([^)/]+\.txt)\)')) {
    Check (Test-Path -LiteralPath (Join-Path $repo "apps\lunet\licenses\$($m.Groups[1].Value)") -PathType Leaf) "missing license text $($m.Groups[1].Value)"
}
Check (Test-Path -LiteralPath (Join-Path $here 'talloc-shim\replace.h') -PathType Leaf) 'talloc shim missing'

if ($OutDir) {
    $manifest = Get-Content -LiteralPath (Join-Path $OutDir 'proot-build-manifest.json') -Raw | ConvertFrom-Json
    Check ($manifest.schema -ceq 'lunet.proot-build.v1') 'manifest schema'
    Check (@($manifest.sources).Count -eq $pins.Count) 'manifest source count'
    foreach ($pin in $pins) {
        Check ($manifest.sources.sha256 -ccontains $pin) "manifest lacks source pin $pin"
    }
    foreach ($patch in $manifest.prootPatches) {
        Check ($notice.Contains($patch)) "source notice does not describe $patch"
    }
    foreach ($path in @('build-proot.ps1', 'talloc-shim\replace.h')) {
        $original = Get-FileHash -LiteralPath (Join-Path $here $path) -Algorithm SHA256
        $bundled = Get-FileHash -LiteralPath (Join-Path $OutDir "sources\$path") -Algorithm SHA256
        Check ($original.Hash -ceq $bundled.Hash) "source bundle differs for $path"
    }
    foreach ($s in $manifest.sources) {
        Check ($pins -contains $s.sha256) "manifest source $($s.file) is not pinned in the script"
        $copy = Join-Path $OutDir "sources\$($s.file)"
        Check ((Get-FileHash -LiteralPath $copy -Algorithm SHA256).Hash.ToLowerInvariant() -ceq $s.sha256) "source copy $($s.file) differs from its pin"
    }
    foreach ($n in @('libproot.so', 'libproot-loader.so')) {
        $h = (Get-FileHash -LiteralPath (Join-Path $OutDir $n) -Algorithm SHA256).Hash.ToLowerInvariant()
        Check ($h -ceq $manifest.outputs.$n) "$n hash differs from manifest"
        $bytes = [IO.File]::ReadAllBytes((Join-Path $OutDir $n))
        Check ($bytes[0] -eq 0x7f -and $bytes[1] -eq 0x45 -and $bytes[4] -eq 2 -and $bytes[18] -eq 0xb7) "$n is not an ELF64 aarch64 file"
    }
    $text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes((Join-Path $OutDir 'libproot.so')))
    Check (-not $text.Contains("libtalloc.so`0")) 'libproot.so references libtalloc.so'
}

if ($failures.Count) { $failures | ForEach-Object { Write-Output "FAIL $_" }; exit 1 }
Write-Output "ok: build-proot checks passed$(if ($OutDir) { ' (with build output)' })"
