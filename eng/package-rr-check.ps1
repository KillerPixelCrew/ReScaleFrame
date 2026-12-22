<#
.SYNOPSIS
Packs tools/rr-check with AMD's signed libraries, for somebody with a card that is not here.
.DESCRIPTION
Builds rr-check in Release and writes rr-check-<version>.zip into -Output: the program, AMD's loader, denoiser
and upscaler with AMD's licence and notices, and a script that runs the check and keeps its result.
NVIDIA's and Intel's files are left out; rr-check says so and goes on without them.
#>
[CmdletBinding()]
param([string]$Output = (Join-Path (Split-Path -Parent $PSScriptRoot) 'build/rr-check'))
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$taskRoot = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'common.ps1')
$taskVersion = (Get-Content -Raw -LiteralPath (Join-Path $taskRoot 'VERSION')).Trim()
$taskPins = (Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'dependencies.json') | ConvertFrom-Json).vendor.fidelityfx
$taskTarget = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $taskRoot 'target' }
Invoke-Checked 'cargo' @('build', '--release', '--locked', '--manifest-path', (Join-Path $taskRoot 'Cargo.toml'), '-p', 'rsf-rr-check')

$taskStage = Join-Path $Output 'rr-check'
if (Test-Path -LiteralPath $taskStage) { Remove-Item -LiteralPath $taskStage -Recurse -Force }
New-Item -ItemType Directory -Force -Path (Join-Path $taskStage 'fidelityfx') | Out-Null
$taskKit = Join-Path $taskRoot 'vendor/fidelityfx/Kits/FidelityFX'
foreach ($taskPin in @($taskPins.sha256, $taskPins.sha256_ray_reconstruction)) {
    foreach ($taskName in $taskPin.PSObject.Properties.Name) {
        if ($taskName -eq 'amd_fidelityfx_framegeneration_dx12.dll') { continue }
        $taskFile = Join-Path $taskKit "signedbin/$taskName"
        if ((Get-FileHash -LiteralPath $taskFile -Algorithm SHA256).Hash -ine $taskPin.$taskName) { throw "$taskName differs from its pinned SHA-256." }
        Copy-Item -LiteralPath $taskFile -Destination (Join-Path $taskStage 'fidelityfx')
    }
}
Copy-Item -LiteralPath (Join-Path $taskKit 'docs/license.md') -Destination (Join-Path $taskStage 'fidelityfx')
Copy-Item -LiteralPath (Join-Path $taskRoot 'vendor/fidelityfx/3rdpartynotice.md') -Destination (Join-Path $taskStage 'fidelityfx')
Copy-Item -LiteralPath (Join-Path $taskTarget 'release/rr-check.exe') -Destination $taskStage
Copy-Item -LiteralPath (Join-Path $taskRoot 'tools/rr-check/README.txt') -Destination $taskStage
Copy-Item -LiteralPath (Join-Path $taskRoot 'LICENSE') -Destination (Join-Path $taskStage 'LICENSE.txt')
# First with AMD's own checks on and little else, then for quality and time.
Set-Content -LiteralPath (Join-Path $taskStage 'run-check.cmd') -Encoding ascii -Value @(
    '@echo off', 'cd /d "%~dp0"',
    'rr-check.exe --only "FSR RR" --validate --quick --out rr-check-result\checked',
    'rr-check.exe --out rr-check-result',
    'echo.', 'echo Done. Please send back the folder rr-check-result.', 'pause')
$taskZip = Join-Path $Output "rr-check-$taskVersion.zip"
if (Test-Path -LiteralPath $taskZip) { Remove-Item -LiteralPath $taskZip -Force }
Compress-Archive -LiteralPath $taskStage -DestinationPath $taskZip
Write-Output $taskZip
