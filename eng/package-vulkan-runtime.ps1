<#
.SYNOPSIS
Collects a release of the Runtime for engines that draw with Vulkan.
.DESCRIPTION
Copies ReScaleFrame.Runtime.dll of a Release build and the corrected FidelityFX Vulkan runtime of
runtime/vulkan/fsr3/build-sdk.ps1 into a new folder, with the notices of what is linked into them and
SHA256SUMS.txt. No file of NVIDIA or Intel is taken. Refuses a tree with changes, a FidelityFX build without its
receipt, and a file that holds the path of a user's folder.
.PARAMETER RuntimeDirectory
Folder with ReScaleFrame.Runtime.dll, such as build/windows-x64/bin/Release.
.PARAMETER FidelityFxDirectory
The runtime folder build-sdk.ps1 wrote, with fsr3-sdk-build.json.
.PARAMETER Output
A folder that does not exist yet.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$RuntimeDirectory,
    [Parameter(Mandatory)][string]$FidelityFxDirectory,
    [Parameter(Mandatory)][string]$Output
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
if (& git -C $root status --porcelain) { throw 'Commit the source of the release first.' }
$commit = (& git -C $root rev-parse HEAD).Trim()
if ($LASTEXITCODE -ne 0) { throw 'The source of the release is no git checkout.' }
if (Test-Path -LiteralPath $Output) { throw "$Output is there already." }

$runtime = Join-Path $RuntimeDirectory 'ReScaleFrame.Runtime.dll'
$fidelity = Join-Path $FidelityFxDirectory 'amd_fidelityfx_vk.dll'
$receipt = Get-Content -LiteralPath (Join-Path $FidelityFxDirectory 'fsr3-sdk-build.json') -Raw | ConvertFrom-Json
if ($receipt.runtimeSha256 -ne (Get-FileHash -LiteralPath $fidelity).Hash) { throw 'The FidelityFX file is not that of its receipt.' }
$recipe = (Get-FileHash -LiteralPath (Join-Path $root 'runtime/vulkan/fsr3/build-sdk.ps1')).Hash
if ($receipt.buildRecipeSha256 -ne $recipe) { throw 'The FidelityFX file was built by another recipe than this one.' }
foreach ($file in $runtime, $fidelity) {
    $bytes = [IO.File]::ReadAllBytes($file)
    foreach ($encoding in [Text.Encoding]::Latin1, [Text.Encoding]::Unicode) {
        if ($encoding.GetString($bytes) -match '[A-Za-z]:[\\/]Users[\\/]') { throw "$file holds the path of a user's folder. Build it with --remap-path-prefix." }
    }
}

# The crates that are linked, at the versions of Cargo.lock.
$tree = & cargo tree --locked --manifest-path (Join-Path $root 'Cargo.toml') -p rsf-orchestrator -e 'normal,no-proc-macro' `
    --target x86_64-pc-windows-msvc --prefix none --format '{p}'
if ($LASTEXITCODE -ne 0) { throw 'cargo tree failed.' }
$linked = $tree | Where-Object { $_ -match '^(\S+) v(\S+)$' } | ForEach-Object { "$($Matches[1]) $($Matches[2])" } | Sort-Object -Unique
$metadata = & cargo metadata --locked --format-version 1 --manifest-path (Join-Path $root 'Cargo.toml') | ConvertFrom-Json
$crates = foreach ($package in $metadata.packages) {
    if ($package.source -and $linked -contains "$($package.name) $($package.version)") {
        $licence = Get-ChildItem -LiteralPath (Split-Path $package.manifest_path) -File | Where-Object Name -Match '^licen[cs]e-mit' | Select-Object -First 1
        if (-not $licence) { throw "$($package.name) has no MIT licence in its crate." }
        [pscustomobject]@{ Name = "$($package.name) $($package.version)"; Text = (Get-Content -LiteralPath $licence.FullName -Raw).Trim() }
    }
}
if (@($crates).Count -ne @($linked).Count) { throw 'Not every linked crate was found.' }

$rule = '=' * 100
$notices = [Collections.Generic.List[string]]::new()
function Add-Notice([string]$Title, [string]$Text) { $notices.Add("$rule`n$Title`n$rule`n`n$($Text.Trim())`n") }
function Read-Notice([string]$Path) { Get-Content -LiteralPath (Join-Path $root $Path) -Raw }
$notices.Add(@"
ReScaleFrame.Runtime.dll

Source: https://github.com/KillerPixelCrew/ReScaleFrame, commit $commit

ReScaleFrame's own code is under the MIT licence. The file also holds sharpening shaders and their constants, which
are ports of OptiScaler's and under the GNU General Public License, version 3 only. The file as a whole is therefore
given out under GPL-3.0-only. All licences follow.
"@)
Add-Notice 'ReScaleFrame' (Read-Notice 'LICENSE')
Add-Notice 'Sharpening shaders (runtime/graphics/src/sharpening)' (Read-Notice 'runtime/graphics/src/sharpening/THIRD_PARTY.md')
Add-Notice 'GNU General Public License, version 3' (Read-Notice 'runtime/graphics/src/sharpening/LICENSE-GPL-3.0.txt')
Add-Notice 'MinHook' (Read-Notice 'vendor/minhook/LICENSE.txt')
Add-Notice 'AMD Anti-Lag 2 SDK' (Read-Notice 'runtime/orchestrator/ANTILAG2-LICENSE.txt')
Add-Notice 'MFG-Unlocker, adapted (runtime/backends/dlss/third_party/mfg_unlocker)' (Read-Notice 'runtime/backends/dlss/third_party/mfg_unlocker/LICENSE')
Add-Notice 'NVIDIA Streamline, for its interface' (Read-Notice 'vendor/streamline/license.txt')
Add-Notice 'AMD FidelityFX SDK, for its interface' (Read-Notice 'vendor/fidelityfx-vulkan/LICENSE.txt')
$rust = Join-Path (& rustc --print sysroot) 'share/doc/rust/licenses/MIT.txt'
Add-Notice 'The Rust standard library, Copyright (c) The Rust Project Contributors, MIT or Apache-2.0' (Get-Content -LiteralPath $rust -Raw)
foreach ($group in $crates | Group-Object Text) { Add-Notice ($group.Group.Name -join ', ') $group.Name }

New-Item -ItemType Directory -Path $Output | Out-Null
Copy-Item -LiteralPath $runtime, $fidelity -Destination $Output
$utf8 = [Text.UTF8Encoding]::new($false)
function Write-Text([string]$Name, [string]$Text) { [IO.File]::WriteAllText((Join-Path $Output $Name), $Text.Replace("`r`n", "`n").TrimEnd() + "`n", $utf8) }
Write-Text 'ReScaleFrame.Runtime.notices.txt' ($notices -join "`n")
Write-Text 'amd_fidelityfx_vk.license.txt' @"
amd_fidelityfx_vk.dll

Built from AMD's FidelityFX SDK 1.1.4, https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK,
commit $($receipt.sdkCommit), with corrections of ReScaleFrame's.
It is not AMD's own file and does not carry AMD's signature. The corrections and the recipe are in
https://github.com/KillerPixelCrew/ReScaleFrame, commit $commit,
runtime/vulkan/fsr3.

$(Read-Notice 'vendor/fidelityfx-vulkan/LICENSE.txt')
"@
$sums = Get-ChildItem -LiteralPath $Output -File | Sort-Object Name | ForEach-Object { "$((Get-FileHash -LiteralPath $_.FullName).Hash.ToLowerInvariant())  $($_.Name)" }
Write-Text 'SHA256SUMS.txt' ($sums -join "`n")
Get-ChildItem -LiteralPath $Output -File | Select-Object Length, Name
