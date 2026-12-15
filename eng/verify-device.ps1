# Opt-in NVIDIA hardware fixtures. The runtime root is a read-only source for the scratch payload.
param(
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Release',
    [string]$BuildDirectory,
    [string]$VendorRoot,
    [switch]$VS2026
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot 'common.ps1')
$root = Split-Path -Parent $PSScriptRoot
if (!$BuildDirectory) { $BuildDirectory = Join-Path $root 'build/windows-x64' }
if (!$VendorRoot) { $VendorRoot = Join-Path $root 'vendor/runtimes' }
$BuildDirectory = [IO.Path]::GetFullPath($BuildDirectory)
$VendorRoot = (Resolve-Path -LiteralPath $VendorRoot).Path
Push-Location -LiteralPath $root
try {
    if (!(Test-Path -LiteralPath (Join-Path $BuildDirectory 'CMakeCache.txt'))) {
        $preset = if ($VS2026) { 'windows-x64-vs18' } else { 'windows-x64' }
        Invoke-Checked cmake @('--preset', $preset, '-B', $BuildDirectory)
    } else {
        Invoke-Checked cmake @('-S', $root, '-B', $BuildDirectory)
    }
    Invoke-Checked cmake @('--build', $BuildDirectory, '--config', $Configuration, '--target', 'rsf_streamline_device_fixtures')
    $panelArgs = @('build', '--locked', '-p', 'rescaleframe-overlay')
    if ($Configuration -eq 'Release') { $panelArgs += '--release' }
    Invoke-Checked cargo $panelArgs
    $manifest = (Invoke-Checked cargo @('metadata','--no-deps','--format-version','1') | ConvertFrom-Json)
    $panel = Join-Path $manifest.target_directory ($Configuration.ToLowerInvariant() + '/rescaleframe_overlay.dll')
    $scratch = Join-Path $BuildDirectory ('device/' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $scratch | Out-Null
    foreach ($family in @('streamline','fidelityfx','xess')) {
        Copy-Item -LiteralPath (Join-Path $VendorRoot $family) -Destination $scratch -Recurse
    }
    $bin = Join-Path $BuildDirectory "bin/$Configuration"
    $bridge = Join-Path $BuildDirectory "fixtures/fg/$Configuration/rsf_d3d11_present_bridge_test.exe"
    Push-Location -LiteralPath $scratch
    $previousPanel = $env:RSF_OVERLAY_DLL
    try {
        $env:RSF_OVERLAY_DLL = (Resolve-Path -LiteralPath $panel).Path
        $failed = @()
        function Test-Fixture([string]$Program, [string[]]$Arguments) {
            Write-Host "Running $Program"
            & $Program @Arguments
            $code = $LASTEXITCODE
            Write-Host "$(Split-Path $Program -Leaf) exited $code"
            if ($code -ne 0) { $script:failed += "$(Split-Path $Program -Leaf) ($code)" }
        }
        Test-Fixture $bridge @((Join-Path $scratch 'streamline'), '0x10de', '--ordering-only')
        Test-Fixture (Join-Path $bin 'rsf_d3d11_host_shared_sr_device.exe') @($scratch)
        Test-Fixture (Join-Path $bin 'rsf_sr_backend_switch_device_test.exe') @($scratch, 'select')
        Test-Fixture (Join-Path $bin 'rsf_sr_backend_switch_device_test.exe') @($scratch, 'dlss-cold')
        Test-Fixture (Join-Path $bin 'rsf_sr_backend_switch_device_test.exe') @($scratch, 'dlss12-cold')
        if ($failed) { throw "Device checks incomplete or failed: $($failed -join ', '). Scratch output in $scratch" }
    } finally {
        $env:RSF_OVERLAY_DLL = $previousPanel
        Pop-Location
    }
    Write-Output "Headless device checks passed. Scratch output in $scratch"
} finally { Pop-Location }
