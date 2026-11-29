# -VS2026 selects the Visual Studio 2026 generator presets for a machine that has no 2022. CI's
# windows-2022 runner uses the default presets, so the two stay separate rather than one preset
# silently picking whichever studio is installed.
param(
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Debug',
    [switch]$VS2026,
    [switch]$Device,
    [string]$VendorRoot
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repoRoot = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'common.ps1')

Push-Location -LiteralPath $repoRoot
try {
    $version = (Get-Content -Raw -LiteralPath 'VERSION').Trim()
    $cargoManifest = Get-Content -Raw -LiteralPath 'Cargo.toml'
    $cargoVersion = [regex]::Match($cargoManifest, '(?m)^version = "([^"]+)"$').Groups[1].Value
    if ($version -ne $cargoVersion) {
        throw 'VERSION and the Cargo workspace version must match.'
    }
    $suffix = if ($VS2026) { '-vs18' } else { '' }
    $preset = 'windows-' + $Configuration.ToLowerInvariant() + $suffix
    Invoke-Checked cmake @('--preset', ('windows-x64' + $suffix))
    Invoke-Checked cmake @('--build', '--preset', $preset)
    Invoke-Checked ctest @('--preset', $preset)
    Invoke-Checked cargo @('fmt', '--all', '--', '--check')
    # The committed bindings drift silently from their headers without this. It needs bindgen-cli 0.72.1;
    # the vendor-header generators take their SDK checkouts as arguments and are run by hand with --check.
    if (Get-Command bindgen -ErrorAction SilentlyContinue) {
        Invoke-Checked python @('-I', 'tools/generate-rust-bindings.py', '--check')
    }
    # Features are additive. The default pass lints the not(feature) code; the all-features pass lints
    # the shipping plugin entries (native-entry, mono-plugin) and every fixture feature.
    Invoke-Checked cargo @('clippy', '--workspace', '--all-targets', '--locked', '--', '-D', 'warnings')
    Invoke-Checked cargo @('clippy', '--workspace', '--all-targets', '--all-features', '--locked', '--', '-D', 'warnings')
    if ($Device) {
        & (Join-Path $PSScriptRoot 'verify-device.ps1') -Configuration $Configuration -VS2026:$VS2026 -VendorRoot $VendorRoot
    }
}
finally {
    Pop-Location
}
