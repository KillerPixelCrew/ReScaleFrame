<#
.SYNOPSIS
Collects a release of the Runtime for engines that draw with Vulkan.
.DESCRIPTION
Copies ReScaleFrame.Runtime.dll of a Release build and the corrected FidelityFX Vulkan runtime of
runtime/vulkan/fsr3/build-sdk.ps1 into a new folder, with the notices of what is linked into them and
SHA256SUMS.txt. With StreamlineDirectory also the corrected Streamline files. No closed file of NVIDIA's or
Intel's is taken. Refuses a tree with changes, a FidelityFX build without its
receipt, and a file that holds the path of a user's folder.
.PARAMETER RuntimeDirectory
Folder with ReScaleFrame.Runtime.dll, such as build/windows-x64/bin/Release.
.PARAMETER FidelityFxDirectory
The runtime folder build-sdk.ps1 wrote, with fsr3-sdk-build.json.
.PARAMETER StreamlineDirectory
The runtime folder of runtime/vulkan/streamline/build-sdk.ps1, with streamline-sdk-build.json. Its
sl.common.dll and sl.interposer.dll go into the release. DLSS frame generation on an engine's Vulkan device
needs these two: NVIDIA's signed files cannot keep its hooks from swapchains of the engine's own. The Runtime
has to be built with RSF_STREAMLINE_VK_RUNTIME naming the same folder and without
RSF_STREAMLINE_VK_SIGNED_SHA256, and then admits that interposer alone. Left out, the release has no DLSS
frame generation on Vulkan.
.PARAMETER Output
A folder that does not exist yet.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$RuntimeDirectory,
    [Parameter(Mandatory)][string]$FidelityFxDirectory,
    [string]$StreamlineDirectory,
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
$streamline = @()
if ($StreamlineDirectory) {
    $built = Get-Content -LiteralPath (Join-Path $StreamlineDirectory 'streamline-sdk-build.json') -Raw | ConvertFrom-Json
    $sources = [ordered]@{
        recipeSha256 = 'build-sdk.ps1'; patchSha256 = 'sdk-fixes/prepare.py'; dispatchSha256 = 'sdk-fixes/ngx-vulkan-dispatch.h'
        selectedDevicePatchSha256 = 'sdk-fixes/selected_device.py'; selectedDeviceConfigSha256 = 'sdk-fixes/selected-device-config.h'
        presentCaptureSha256 = 'present-capture.h'
    }
    foreach ($name in $sources.Keys) {
        $now = (Get-FileHash -LiteralPath (Join-Path $root "runtime/vulkan/streamline/$($sources[$name])")).Hash
        if ($built.$name -ne $now) { throw "The Streamline files were built with another $($sources[$name]) than this one." }
    }
    $streamline = foreach ($name in 'sl.common.dll', 'sl.interposer.dll') {
        $file = Join-Path $StreamlineDirectory $name
        if ($built.binaries.$name -ne (Get-FileHash -LiteralPath $file).Hash) { throw "$name is not that of its receipt." }
        $file
    }
    # The Runtime holds the digest of the one interposer it admits. (The compiler may cut it up, but not below
    # eight bytes.)
    $digest = [Text.Encoding]::Latin1.GetString([Convert]::FromHexString($built.binaries.'sl.interposer.dll'))
    $image = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($runtime))
    $missing = 0, 8, 16, 24 | Where-Object { -not $image.Contains($digest.Substring($_, 8), [StringComparison]::Ordinal) }
    if ($null -ne $missing) {
        throw 'The Runtime was built for another sl.interposer.dll. Name this folder in RSF_STREAMLINE_VK_RUNTIME and build it again.'
    }
}
foreach ($file in @($runtime, $fidelity) + $streamline) {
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
Copy-Item -LiteralPath (@($runtime, $fidelity) + $streamline) -Destination $Output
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
if ($streamline) {
    Write-Text 'streamline-vulkan.license.txt' @"
sl.common.dll, sl.interposer.dll

Built from NVIDIA's Streamline SDK 2.14.1, https://github.com/NVIDIA-RTX/Streamline,
commit $($built.sdkCommit), with corrections of ReScaleFrame's.
They are not NVIDIA's own files and do not carry NVIDIA's signature. The corrections and the recipe are in
https://github.com/KillerPixelCrew/ReScaleFrame, commit $commit,
runtime/vulkan/streamline.

$(Read-Notice 'vendor/streamline/license.txt')
"@
}
$sums = Get-ChildItem -LiteralPath $Output -File | Sort-Object Name | ForEach-Object { "$((Get-FileHash -LiteralPath $_.FullName).Hash.ToLowerInvariant())  $($_.Name)" }
Write-Text 'SHA256SUMS.txt' ($sums -join "`n")
Get-ChildItem -LiteralPath $Output -File | Select-Object Length, Name
