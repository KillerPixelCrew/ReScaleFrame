# Deploy an existing native build. GameDirectory is Anomaly's bin directory or the other game's root.
[CmdletBinding(SupportsShouldProcess)]
param(
    [Parameter(Mandatory)][ValidateSet('Anomaly', 'SkyrimSE', 'Fallout4', 'RDR2')][string]$Game,
    [Parameter(Mandatory)][string]$GameDirectory,
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Release',
    [string]$BuildDirectory,
    [string]$PayloadRoot
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'common.ps1')
if (!$BuildDirectory) { $BuildDirectory = Join-Path $root 'build/windows-x64' }
if (!$PayloadRoot) { $PayloadRoot = $root }
$gameRoot = (Resolve-Path -LiteralPath $GameDirectory).Path
$bin = Join-Path $BuildDirectory "bin/$Configuration"
$processName = switch ($Game) {
    Anomaly { 'AnomalyDX*' }
    SkyrimSE { 'SkyrimSE' }
    Fallout4 { 'Fallout4' }
    RDR2 { 'RDR2' }
}
if (!(Get-ChildItem -LiteralPath $gameRoot -File -Filter "$processName.exe")) {
    throw "Expected $processName.exe in $gameRoot"
}
function Assert-GameStopped {
    if (Get-Process -Name $processName -ErrorAction SilentlyContinue) { throw "Close $Game before deploying." }
    if ($Game -eq 'Anomaly') {
        foreach ($process in Get-Process) {
            if ($process.Path -and [IO.Path]::GetDirectoryName($process.Path) -eq $gameRoot) {
                throw "Close $($process.ProcessName) in Anomaly's bin directory before deploying."
            }
        }
    }
}
Assert-GameStopped
$files = [ordered]@{
    'ReScaleFrame/ReScaleFrame.Runtime.dll' = Join-Path $bin 'ReScaleFrame.Runtime.dll'
    'ReScaleFrame/rescaleframe_overlay.dll' = Join-Path $bin 'rescaleframe_overlay.dll'
}
$entry = "ReScaleFrame.Game.$Game.dll"
switch ($Game) {
    Anomaly {
        $files['dinput8.dll'] = Join-Path $BuildDirectory "thin/bin/$Configuration/dinput8.dll"
        $files["ReScaleFrame/$entry"] = Join-Path $bin $entry
    }
    RDR2 {
        $files['ReScaleFrame.RDR2.asi'] = Join-Path $BuildDirectory "rdr2/bin/$Configuration/ReScaleFrame.RDR2.asi"
        $files["ReScaleFrame/$entry"] = Join-Path $bin $entry
    }
    default {
        $files['xinput1_3.dll'] = Join-Path $BuildDirectory "plugin-carrier/bin/$Configuration/xinput1_3.dll"
        $files['ReScaleFrame/ReScaleFrame.Entry.dll'] = Join-Path $bin $entry
    }
}
foreach ($pair in (Get-RsfVendorPayload $PayloadRoot).GetEnumerator()) {
    $files["ReScaleFrame/$($pair.Key)"] = $pair.Value
}
$tempPack = $null
try {
    if ($Game -eq 'Anomaly') {
        # The same authored source, pack builder and inspection used by package-anomaly.py motion_plan.
        $tempPack = [IO.Path]::GetTempFileName()
        Invoke-Checked python @('-I', (Join-Path $root 'tools/rsf_shader_pack.py'), 'build',
            (Join-Path $root 'games/anomaly/patches/motion'), $tempPack) | Out-Null
        $files['ReScaleFrame/patches/motion.rsfpatch'] = $tempPack
    }
    $plan = foreach ($pair in $files.GetEnumerator()) {
        $dst = Join-Path $gameRoot $pair.Key
        if (Test-Path -LiteralPath $dst -PathType Container) { throw "Deployment file is a directory: $dst" }
        [pscustomobject]@{
            Name = $pair.Key
            Source = (Resolve-Path -LiteralPath $pair.Value).Path
            Hash = (Get-FileHash -LiteralPath $pair.Value -Algorithm SHA256).Hash
            Destination = $dst
            Existed = Test-Path -LiteralPath $dst -PathType Leaf
        }
    }
    if (!$PSCmdlet.ShouldProcess($gameRoot, "Back up and deploy $($plan.Count) files for $Game")) {
        $plan | Select-Object Name, Source, Hash
        return
    }
    Assert-GameStopped
    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss-fffffff'
    $backup = Join-Path $root ".local/deploy-backups/$Game-$stamp"
    New-Item -ItemType Directory -Path $backup | Out-Null
    foreach ($file in $plan | Where-Object Existed) {
        $saved = Join-Path $backup $file.Name
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $saved) | Out-Null
        Copy-Item -LiteralPath $file.Destination -Destination $saved
    }
    $plan | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $backup 'deployment.json') -Encoding utf8
    Assert-GameStopped
    $written = @()
    try {
        foreach ($file in $plan) {
            New-Item -ItemType Directory -Force -Path (Split-Path -Parent $file.Destination) | Out-Null
            $written += $file
            Copy-Item -LiteralPath $file.Source -Destination $file.Destination -Force
            if ((Get-FileHash -LiteralPath $file.Destination -Algorithm SHA256).Hash -ne $file.Hash) {
                throw "Hash mismatch for $($file.Name)"
            }
        }
    } catch {
        foreach ($file in $written) {
            if ($file.Existed) {
                Copy-Item -LiteralPath (Join-Path $backup $file.Name) -Destination $file.Destination -Force
            } elseif (Test-Path -LiteralPath $file.Destination -PathType Leaf) {
                Remove-Item -LiteralPath $file.Destination
            }
        }
        throw
    }
    Write-Output "Deployed $($plan.Count) verified files for $Game. Backup in $backup"
} finally {
    if ($tempPack) { [IO.File]::Delete($tempPack) }
}
