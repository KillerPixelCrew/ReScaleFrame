<#
.SYNOPSIS
Builds the pinned FidelityFX Vulkan runtime with its luma-history storage format corrected.
.DESCRIPTION
Copies tracked sdk/ and ffx-api/ sources into a fresh artifacts directory, applies the
guarded upstream issue 161 correction, and builds the SDK's own API target and shaders.
The vendor submodule remains unchanged. Output contains amd_fidelityfx_vk.dll and a
hash receipt required by prepare-native-bundle.ps1's Fsr3RuntimeDirectory override.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$HostRoot,
    [string]$SdkRoot = (Join-Path $HostRoot 'sdk/fidelityfx-vk'),
    [string]$OutputDirectory = (Join-Path $HostRoot 'artifacts/rescaleframe/fsr3-sdk/Release/win-x64'),
    [string]$VulkanSdkRoot = $env:VULKAN_SDK,
    [ValidateSet('Release','RelWithDebInfo')][string]$Configuration = 'Release',
    [ValidateRange(1,4)][int]$Parallel = 4,
    [ValidateRange(1,4)][int]$ShaderThreads = 1,
    [switch]$SwapchainTrace
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '../../../eng/godot-artifacts.ps1')
. (Join-Path $PSScriptRoot 'sdk-fixes/line-width.ps1')
$projectRoot = (Resolve-Path -LiteralPath $HostRoot).Path
$sdkRoot = (Resolve-Path -LiteralPath $SdkRoot).Path
$artifactsRoot = [IO.Path]::GetFullPath((Join-Path $projectRoot 'artifacts'))
$output = [IO.Path]::GetFullPath($OutputDirectory)
if (-not $output.StartsWith($artifactsRoot + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
    throw 'The SDK build output must be a fresh directory inside this repository artifacts/.'
}
$fixPath = Join-Path $PSScriptRoot 'sdk-fixes/luma-history-format.json'
$fix = Get-Content -LiteralPath $fixPath -Raw | ConvertFrom-Json
$commit = (& git -C $sdkRoot rev-parse HEAD).Trim()
if ($LASTEXITCODE -ne 0 -or $commit -ne $fix.sdkCommit) { throw 'The FSR3 correction requires the pinned FidelityFX SDK commit.' }
$dirty = & git -C $sdkRoot status --porcelain --untracked-files=no
if ($LASTEXITCODE -ne 0 -or $dirty) { throw 'FidelityFX SDK tracked sources must be unchanged before staging.' }
$lineWidthFix = Get-RsfFfxLineWidthFix
if ($lineWidthFix.sdkCommit -ne $commit) { throw 'Pipeline line-width correction requires the pinned SDK commit.' }
$lineWidthFixHash = (Get-FileHash -LiteralPath (Join-Path $PSScriptRoot 'sdk-fixes/line-width.json')).Hash
$lineWidthHelperHash = (Get-FileHash -LiteralPath (Join-Path $PSScriptRoot 'sdk-fixes/line-width.ps1')).Hash
$recipeHash = (Get-FileHash -LiteralPath $PSCommandPath -Algorithm SHA256).Hash
$wsiHeader = Join-Path $PSScriptRoot 'wsi-dispatch.h'
$wsiHeaderHash = (Get-FileHash -LiteralPath $wsiHeader).Hash
$fixHash = (Get-FileHash -LiteralPath $fixPath -Algorithm SHA256).Hash
$lifetimeFixPath = Join-Path $PSScriptRoot 'sdk-fixes/swapchain-lifetime.json'
$lifetimeFix = Get-Content -LiteralPath $lifetimeFixPath -Raw | ConvertFrom-Json
$lifetimeFixHash = (Get-FileHash -LiteralPath $lifetimeFixPath -Algorithm SHA256).Hash
if ($lifetimeFix.sdkCommit -ne $commit) { throw 'Swapchain corrections require the pinned SDK commit.' }
$storageFixPath = Join-Path $PSScriptRoot 'sdk-fixes/fsr2-storage-formats.json'
$storageFix = Get-Content -LiteralPath $storageFixPath -Raw | ConvertFrom-Json
$storageFixHash = (Get-FileHash -LiteralPath $storageFixPath -Algorithm SHA256).Hash
if ($storageFix.sdkCommit -ne $commit) { throw 'Storage format corrections require the pinned SDK commit.' }
$poolFixPath = Join-Path $PSScriptRoot 'sdk-fixes/descriptor-pool-size.json'
$poolFix = Get-Content -LiteralPath $poolFixPath -Raw | ConvertFrom-Json
$poolFixHash = (Get-FileHash -LiteralPath $poolFixPath -Algorithm SHA256).Hash
if ($poolFix.sdkCommit -ne $commit) { throw 'Descriptor pool correction requires the pinned SDK commit.' }
$cpuFixPath = Join-Path $PSScriptRoot 'sdk-fixes/presenter-cpu-drain.json'
$cpuFix = Get-Content -LiteralPath $cpuFixPath -Raw | ConvertFrom-Json
$cpuFixHash = (Get-FileHash -LiteralPath $cpuFixPath -Algorithm SHA256).Hash
if ($cpuFix.sdkCommit -ne $commit) { throw 'Presenter CPU completion correction requires the pinned SDK commit.' }
$traceFixPath = Join-Path $PSScriptRoot 'sdk-fixes/swapchain-trace.json'
$traceFix = Get-Content -LiteralPath $traceFixPath -Raw | ConvertFrom-Json
$traceFixHash = (Get-FileHash -LiteralPath $traceFixPath -Algorithm SHA256).Hash
$traceHeader = Join-Path $PSScriptRoot 'sdk-fixes/swapchain-trace.h'
$traceHeaderHash = (Get-FileHash -LiteralPath $traceHeader -Algorithm SHA256).Hash
if ($traceFix.sdkCommit -ne $commit) { throw 'Swapchain diagnostics require the pinned SDK commit.' }
$glslang = (Join-Path $sdkRoot 'sdk/tools/binary_store/glslangValidator.exe').Replace('\','/')
$glslangHash = (Get-FileHash -LiteralPath $glslang -Algorithm SHA256).Hash
if (Test-Path -LiteralPath $output) {
    $cachedReceiptPath = Join-Path $output 'runtime/fsr3-sdk-build.json'
    $cachedBinaryPath = Join-Path $output 'runtime/amd_fidelityfx_vk.dll'
    if ((Test-Path -LiteralPath $cachedReceiptPath -PathType Leaf) -and
        (Test-Path -LiteralPath $cachedBinaryPath -PathType Leaf)) {
        $cached = Get-Content -LiteralPath $cachedReceiptPath -Raw | ConvertFrom-Json
        Assert-RsfFfxLineWidthReceipt $cached (Join-Path $output 'source')
        if ($cached.schema -eq 2 -and $cached.sdkCommit -eq $commit -and
            $cached.configuration -eq $Configuration -and $cached.patchSha256 -eq $fixHash -and
            $cached.buildRecipeSha256 -eq $recipeHash -and $cached.swapchainLifetimePatchSha256 -eq $lifetimeFixHash -and
            $cached.fsr2StoragePatchSha256 -eq $storageFixHash -and $cached.shaderCompilerSha256 -eq $glslangHash -and
            $cached.descriptorPoolPatchSha256 -eq $poolFixHash -and
            $cached.presenterCpuDrainPatchSha256 -eq $cpuFixHash -and $cached.wsiDispatchHeaderSha256 -eq $wsiHeaderHash -and
            $cached.PSObject.Properties['swapchainTraceEnabled'] -and $cached.swapchainTraceEnabled -eq $SwapchainTrace.IsPresent -and
            $cached.swapchainTracePatchSha256 -eq $traceFixHash -and $cached.swapchainTraceHeaderSha256 -eq $traceHeaderHash -and
            $cached.runtimeSha256 -eq (Get-FileHash -LiteralPath $cachedBinaryPath -Algorithm SHA256).Hash) {
            Write-Host "Using verified corrected FidelityFX runtime: $cachedBinaryPath"
            return
        }
    }
    throw 'Existing SDK output has no matching corrected build receipt. Choose a fresh SDK build output directory.'
}
$cmake = (Get-Command cmake.exe -ErrorAction Stop).Source
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
if (-not (Test-Path -LiteralPath $vswhere -PathType Leaf)) { throw 'Visual Studio Installer vswhere.exe is required.' }
$instances = @((& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -format json) | ConvertFrom-Json)
if ($LASTEXITCODE -ne 0 -or $instances.Count -ne 1) { throw 'Visual Studio with x64 C++ build tools is required.' }
$instance = $instances[0]
$generator = switch ([int]($instance.installationVersion.Split('.')[0])) {
    18 { 'Visual Studio 18 2026' }
    17 { 'Visual Studio 17 2022' }
    default { throw 'This SDK build requires Visual Studio 2022 or 2026.' }
}
$toolsets = @(Get-ChildItem -LiteralPath (Join-Path $instance.installationPath 'VC/Tools/MSVC') -Directory | Sort-Object Name -Descending)
if ($toolsets.Count -eq 0) { throw 'Visual Studio MSVC tools are missing.' }
$compiler = Join-Path $toolsets[0].FullName 'bin/Hostx64/x64/cl.exe'
if (-not (Test-Path -LiteralPath $compiler -PathType Leaf)) { throw 'The selected Visual Studio x64 compiler is missing.' }
if (-not $VulkanSdkRoot) { throw 'Specify -VulkanSdkRoot or set VULKAN_SDK.' }
$vulkanRoot = (Resolve-Path -LiteralPath $VulkanSdkRoot).Path
foreach ($relative in @('Include/vulkan/vulkan.h','Lib/vulkan-1.lib')) {
    if (-not (Test-Path -LiteralPath (Join-Path $vulkanRoot $relative) -PathType Leaf)) { throw "Missing Vulkan SDK input: $relative" }
}
foreach ($relative in @('sdk/tools/binary_store/FidelityFX_SC.exe','sdk/tools/binary_store/glslangValidator.exe','ffx-api/CMakeLists.txt')) {
    if (-not (Test-Path -LiteralPath (Join-Path $sdkRoot $relative) -PathType Leaf)) { throw "Missing pinned FidelityFX build input: $relative" }
}
$tracked = @(& git -C $sdkRoot ls-files -- sdk ffx-api LICENSE.txt)
if ($LASTEXITCODE -ne 0 -or $tracked.Count -eq 0) { throw 'Could not enumerate the pinned SDK sources.' }
$source = Join-Path $output 'source'
$build = Join-Path $output 'build'
$runtime = Join-Path $output 'runtime'
New-Item -ItemType Directory -Path $source -Force | Out-Null
foreach ($relative in $tracked) {
    $destination = Join-Path $source $relative
    New-Item -ItemType Directory -Path (Split-Path $destination -Parent) -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $sdkRoot $relative) -Destination $destination
}
Set-RsfFfxLineWidth $source $commit
$callback = Join-Path $source $fix.file
$beforeHash = (Get-FileHash -LiteralPath $callback -Algorithm SHA256).Hash
$text = [IO.File]::ReadAllText($callback)
if ([regex]::Matches($text, [regex]::Escape($fix.before)).Count -ne 1 -or $text.Contains($fix.after)) {
    throw 'The pinned luma-history declaration differs from the reviewed correction.'
}
$resourceSource = [IO.File]::ReadAllText((Join-Path $source 'sdk/src/components/fsr3upscaler/ffx_fsr3upscaler.cpp'))
foreach ($number in @(1,2)) {
    $pattern = 'FFX_FSR3UPSCALER_RESOURCE_IDENTIFIER_LUMA_HISTORY_' + $number + ',[^\r\n]+\r?\n\s*FFX_SURFACE_FORMAT_R16G16B16A16_FLOAT,'
    if ([regex]::Matches($resourceSource, $pattern).Count -ne 1) { throw 'The SDK luma-history resource is no longer the reviewed RGBA16F image.' }
}
[IO.File]::WriteAllText($callback, $text.Replace($fix.before, $fix.after), [Text.UTF8Encoding]::new($false))
foreach ($replacement in $lifetimeFix.replacements) {
    $path = Join-Path $source $replacement.file
    $code = [IO.File]::ReadAllText($path).Replace("`r`n", "`n")
    if ([regex]::Matches($code, [regex]::Escape($replacement.before)).Count -ne 1) {
        throw "Pinned SDK swapchain correction anchor changed: $($replacement.file)"
    }
    [IO.File]::WriteAllText($path, $code.Replace($replacement.before, $replacement.after), [Text.UTF8Encoding]::new($false))
}
$afterHash = (Get-FileHash -LiteralPath $callback -Algorithm SHA256).Hash
$storagePath = Join-Path $source $storageFix.file
$storageText = [IO.File]::ReadAllText($storagePath)
$storageResources = [IO.File]::ReadAllText((Join-Path $source $storageFix.resources))
foreach ($replacement in $storageFix.replacements) {
    $pattern = [regex]::Escape($replacement.identifier) + ',\s*L"[^"]+",\s*FFX_RESOURCE_TYPE_TEXTURE2D,\s*[^\r\n]+\r?\n\s*' + [regex]::Escape($replacement.format) + ','
    if ([regex]::Matches($storageResources, $pattern).Count -ne 1 -or
        [regex]::Matches($storageText, [regex]::Escape($replacement.before)).Count -ne 1) {
        throw "Pinned FSR2 storage declaration or allocation changed: $($replacement.identifier)"
    }
    $storageText = $storageText.Replace($replacement.before, $replacement.after)
}
[IO.File]::WriteAllText($storagePath, $storageText, [Text.UTF8Encoding]::new($false))
$poolPath = Join-Path $source $poolFix.file
$poolText = [IO.File]::ReadAllText($poolPath)
if ([regex]::Matches($poolText, [regex]::Escape($poolFix.before)).Count -ne 1) { throw 'Pinned global descriptor pool count changed.' }
[IO.File]::WriteAllText($poolPath, $poolText.Replace($poolFix.before, $poolFix.after), [Text.UTF8Encoding]::new($false))
foreach ($replacement in $cpuFix.replacements) {
    $path = Join-Path $source $replacement.file
    $code = [IO.File]::ReadAllText($path).Replace("`r`n", "`n")
    $expectedCount = if ($replacement.PSObject.Properties['count']) { [int]$replacement.count } else { 1 }
    if ([regex]::Matches($code, [regex]::Escape($replacement.before)).Count -ne $expectedCount) {
        throw "Pinned SDK presenter CPU completion anchor changed: $($replacement.file)"
    }
    [IO.File]::WriteAllText($path, $code.Replace($replacement.before, $replacement.after), [Text.UTF8Encoding]::new($false))
}
Copy-RsfGodotArtifact $wsiHeader (Join-Path $source 'sdk/src/backends/vk/FrameInterpolationSwapchain/rsf-wsi-dispatch.h')
if ($SwapchainTrace) {
    foreach ($replacement in $traceFix.replacements) {
        $path = Join-Path $source $replacement.file
        $code = [IO.File]::ReadAllText($path).Replace("`r`n", "`n")
        $expectedCount = if ($replacement.PSObject.Properties['count']) { [int]$replacement.count } else { 1 }
        if ([regex]::Matches($code, [regex]::Escape($replacement.before)).Count -ne $expectedCount) {
            throw "Pinned SDK swapchain diagnostic anchor changed: $($replacement.file)"
        }
        [IO.File]::WriteAllText($path, $code.Replace($replacement.before, $replacement.after), [Text.UTF8Encoding]::new($false))
    }
    Copy-RsfGodotArtifact $traceHeader (Join-Path $source 'sdk/src/backends/vk/FrameInterpolationSwapchain/rsf-swapchain-trace.h')
}
# The SDK otherwise gives every shader compiler the entire host CPU thread count.
# Limit only staged build scheduling; shader flags and permutations remain identical.
$shaderCommands = Join-Path $source 'sdk/include/FidelityFX/gpu/CMakeCompileShaders.txt'
$commandsText = [IO.File]::ReadAllText($shaderCommands)
$threadAnchor = 'set(SC_ARGS ${BASE_ARGS} ${API_BASE_ARGS} ${PERMUTATION_ARGS})'
$threadAnchors = [regex]::Matches($commandsText, [regex]::Escape($threadAnchor)).Count
if ($threadAnchors -ne 1) { throw 'The pinned SDK shader scheduling function changed.' }
$threadReplacement = 'set(SC_ARGS -num-threads=' + $ShaderThreads + ' "-glslangexe=' + $glslang + '" ${BASE_ARGS} ${API_BASE_ARGS} ${PERMUTATION_ARGS})'
[IO.File]::WriteAllText($shaderCommands, $commandsText.Replace($threadAnchor, $threadReplacement), [Text.UTF8Encoding]::new($false))
$previousVulkanSdk = $env:VULKAN_SDK
# Same sources and tools, same bytes: without it the linker writes the time of the build into the DLL.
$previousCl = $env:_CL_
$previousLink = $env:_LINK_
$lineWidthSources = Get-RsfFfxLineWidthSources $source
try {
    $env:VULKAN_SDK = $vulkanRoot
    $env:_CL_ = "$previousCl /Brepro".Trim()
    $env:_LINK_ = "$previousLink /Brepro".Trim()
    & $cmake -S (Join-Path $source 'ffx-api') -B $build -G $generator -A x64 `
        "-DCMAKE_GENERATOR_INSTANCE=$($instance.installationPath)" -DFFX_API_BACKEND=VK_X64 `
        "-DVulkan_INCLUDE_DIR=$(Join-Path $vulkanRoot 'Include')" "-DVulkan_LIBRARY=$(Join-Path $vulkanRoot 'Lib/vulkan-1.lib')"
    if ($LASTEXITCODE -ne 0) { throw "FidelityFX SDK configure failed: $LASTEXITCODE" }
    & $cmake --build $build --config $Configuration --target amd_fidelityfx_vk --parallel $Parallel
    if ($LASTEXITCODE -ne 0) { throw "FidelityFX SDK build failed: $LASTEXITCODE" }
    if ((Get-FileHash -LiteralPath $glslang -Algorithm SHA256).Hash -ne $glslangHash) { throw 'Pinned shader compiler changed during the build.' }
} finally {
    $env:VULKAN_SDK = $previousVulkanSdk
    $env:_CL_ = $previousCl
    $env:_LINK_ = $previousLink
}
$binaryName = if ($Configuration -eq 'Release') { 'amd_fidelityfx_vk.dll' } else { 'amd_fidelityfx_vkdrel.dll' }
$built = Join-Path $source "ffx-api/bin/$binaryName"
if (-not (Test-Path -LiteralPath $built -PathType Leaf)) { throw "The SDK build did not produce $built" }
New-Item -ItemType Directory -Path $runtime -Force | Out-Null
$destination = Join-Path $runtime 'amd_fidelityfx_vk.dll'
Copy-RsfGodotArtifact $built $destination
$receipt = [ordered]@{
    schema=2; fix=$fix.id; upstream=$fix.upstream; sdkCommit=$commit; configuration=$Configuration
    lineWidthSourceCommit=$lineWidthFix.sdkCommit; lineWidthCorrectionCommit=$lineWidthFix.correctionCommit
    lineWidthPatchSha256=$lineWidthFixHash; lineWidthHelperSha256=$lineWidthHelperHash; lineWidthSources=$lineWidthSources
    callback=$fix.file; sourceBeforeSha256=$beforeHash; sourceAfterSha256=$afterHash
    patchSha256=$fixHash; buildRecipeSha256=$recipeHash; swapchainLifetimePatchSha256=$lifetimeFixHash
    fsr2StoragePatchSha256=$storageFixHash
    descriptorPoolPatchSha256=$poolFixHash
    presenterCpuDrainPatchSha256=$cpuFixHash
    swapchainTraceEnabled=$SwapchainTrace.IsPresent
    swapchainTracePatchSha256=$traceFixHash
    swapchainTraceHeaderSha256=$traceHeaderHash
    wsiDispatchHeaderSha256=$wsiHeaderHash
    runtimeSha256=(Get-FileHash -LiteralPath $destination -Algorithm SHA256).Hash
    cmake=$cmake; compiler=$compiler; generator=$generator; vulkanSdk=$vulkanRoot
    parallel=$Parallel; shaderThreads=$ShaderThreads
    shaderCompiler=$glslang; shaderCompilerSha256=$glslangHash
}
Assert-RsfFfxLineWidthReceipt ($receipt | ConvertTo-Json -Depth 5 | ConvertFrom-Json) $source
$receipt | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $runtime 'fsr3-sdk-build.json') -Encoding utf8
Copy-Item -LiteralPath (Join-Path $sdkRoot 'LICENSE.txt') -Destination (Join-Path $runtime 'LICENSE.txt')
Copy-Item -LiteralPath (Join-Path $sdkRoot 'sdk/LICENSE.txt') -Destination (Join-Path $runtime 'sdk-LICENSE.txt')
Write-Host "Corrected FidelityFX runtime and hash receipt: $runtime"
