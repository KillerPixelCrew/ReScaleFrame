// SPDX-License-Identifier: MIT
#pragma once
#include "sdk_records.h"
#include "sdk_sr_options.h"
#include <sl.h>
#include <sl_dlss.h>
#include <sl_dlss_d.h>
#include <sl_reflex.h>
#include <sl_pcl.h>
#include <type_traits>

/* Native SDK layout assertions for the Rust Streamline callers. sl.h is C++
   only, so tests/dlss_sr_layout_facts.cpp compiles this header. */

static_assert(sl::kSDKVersion == 0x0002000e0001fedcull);
static_assert(sl::kFeaturePCL == 4 && sl::kFeatureReflex == 3 &&
    sl::kFeatureDLSS_G == 1000 && sl::kFeatureDLSS == 0);
static_assert(uint32_t(sl::EngineType::eCustom) == 0 && uint32_t(sl::RenderAPI::eVulkan) == 2);
static_assert(uint32_t(sl::LogLevel::eDefault) == 1 && uint32_t(sl::LogLevel::eVerbose) == 2);
static_assert((uint64_t(sl::PreferenceFlags::eUseManualHooking) |
    uint64_t(sl::PreferenceFlags::eUseFrameBasedResourceTagging)) == 132);
static_assert(sl::Boolean::eFalse == 0 && sl::Boolean::eTrue == 1);
static_assert(sizeof(wchar_t) == sizeof(uint16_t));
static_assert(sizeof(sl::BaseStructure) == sizeof(rsf_slvk_sdk_header));
static_assert(sizeof(sl::Preferences) == sizeof(rsf_slvk_sdk_preferences) &&
    alignof(sl::Preferences) == alignof(rsf_slvk_sdk_preferences) &&
    __is_trivially_copyable(sl::Preferences));
static_assert(sizeof(sl::Constants) == sizeof(rsf_slvk_sdk_constants) &&
    alignof(sl::Constants) == alignof(rsf_slvk_sdk_constants) &&
    __is_trivially_copyable(sl::Constants));
static_assert(sizeof(sl::Resource) == sizeof(rsf_slvk_sdk_resource) &&
    alignof(sl::Resource) == alignof(rsf_slvk_sdk_resource) &&
    __is_trivially_copyable(sl::Resource));
static_assert(sizeof(sl::ResourceTag) == sizeof(rsf_slvk_sdk_tag) &&
    alignof(sl::ResourceTag) == alignof(rsf_slvk_sdk_tag) &&
    __is_trivially_copyable(sl::ResourceTag));
static_assert(sizeof(sl::ReflexOptions) == sizeof(rsf_slvk_sdk_reflex_options) &&
    alignof(sl::ReflexOptions) == alignof(rsf_slvk_sdk_reflex_options) &&
    __is_trivially_copyable(sl::ReflexOptions));
static_assert(sizeof(sl::PCLOptions) == sizeof(rsf_slvk_sdk_pcl_options) &&
    alignof(sl::PCLOptions) == alignof(rsf_slvk_sdk_pcl_options) &&
    __is_trivially_copyable(sl::PCLOptions));
static_assert(uint32_t(sl::PCLHotKey::eUsePingMessage) == 0);
static_assert(uint32_t(sl::ResourceType::eTex2d) == 0 &&
    sl::ResourceLifecycle::eOnlyValidNow == 0 && sl::ResourceLifecycle::eValidUntilPresent == 1);
static_assert(sl::kBufferTypeDepth == 0 && sl::kBufferTypeMotionVectors == 1 &&
    sl::kBufferTypeHUDLessColor == 2 && sl::kBufferTypeUIColorAndAlpha == 23);
static_assert(sl::kBufferTypeScalingInputColor == 3 && sl::kBufferTypeScalingOutputColor == 4 &&
    sl::kBufferTypeBiasCurrentColorHint == 29);
static_assert(sl::ResourceLifecycle::eValidUntilEvaluate == 2);
static_assert(int32_t(sl::Result::eOk) == 0 && int32_t(sl::Result::eErrorExceptionHandler) == 24 &&
    int32_t(sl::Result::eWarnOutOfVRAM) == 39);
static_assert(uint32_t(sl::LogType::eInfo) == 0 && uint32_t(sl::LogType::eWarn) == 1 &&
    uint32_t(sl::LogType::eError) == 2);
static_assert(uint32_t(sl::ReflexMode::eOff) == 0 && uint32_t(sl::ReflexMode::eLowLatency) == 1 &&
    uint32_t(sl::ReflexMode::eLowLatencyWithBoost) == 2);
static_assert(sizeof(sl::Result) == sizeof(int32_t) && sizeof(sl::PCLMarker) == sizeof(uint32_t));
static_assert(sizeof(sl::APIError) == sizeof(int32_t) && offsetof(sl::APIError, vkRes) == 0);
/* sdk_guard.c calls operator uint32_t through vtable slot 0: the token has a
   vtable pointer before its base and no other virtual member. */
static_assert(std::is_polymorphic_v<sl::FrameToken> &&
    sizeof(sl::FrameToken) == sizeof(void*) + sizeof(sl::BaseStructure));
static_assert(sizeof(sl::ViewportHandle) == sizeof(rsf_slvk_sdk_viewport) &&
    alignof(sl::ViewportHandle) == alignof(rsf_slvk_sdk_viewport) &&
    __is_trivially_copyable(sl::ViewportHandle));
static_assert(sl::ViewportHandle::s_structType.data1 == 0x171b6435);
static_assert(sizeof(sl::AdapterInfo) == sizeof(rsf_slvk_sdk_adapter) &&
    alignof(sl::AdapterInfo) == alignof(rsf_slvk_sdk_adapter));
static_assert(sl::AdapterInfo::s_structType.data1 == 0x0677315f);
static_assert(sizeof(sl::ReflexState) == sizeof(rsf_slvk_sdk_reflex_state) &&
    alignof(sl::ReflexState) == alignof(rsf_slvk_sdk_reflex_state));
static_assert(sl::ReflexState::s_structType.data1 == 0xf0bb5985);
static_assert(sl::kReflexFrameReportCount == 64);
static_assert(sizeof(sl::ReflexReport) == sizeof(rsf_slvk_sdk_reflex_report) &&
    alignof(sl::ReflexReport) == alignof(rsf_slvk_sdk_reflex_report));
static_assert(sl::ReflexReport::s_structType.data1 == 0x0d569b37);
static_assert(sizeof(sl::ReflexReport2) == sizeof(rsf_slvk_sdk_reflex_report2) &&
    alignof(sl::ReflexReport2) == alignof(rsf_slvk_sdk_reflex_report2));
static_assert(sl::ReflexReport2::s_structType.data1 == 0x68bb0632);
static_assert(sizeof(sl::Version) == sizeof(rsf_slvk_sdk_version));
static_assert(sizeof(sl::FeatureVersion) == sizeof(rsf_slvk_sdk_feature_version) &&
    alignof(sl::FeatureVersion) == alignof(rsf_slvk_sdk_feature_version));
static_assert(sl::FeatureVersion::s_structType.data1 == 0x6d5b51f0);
static_assert(sizeof(sl::FeatureRequirements) == sizeof(rsf_slvk_sdk_requirements) &&
    alignof(sl::FeatureRequirements) == alignof(rsf_slvk_sdk_requirements));
static_assert(sl::FeatureRequirements::s_structType.data1 == 0x66714097);
static_assert(uint32_t(sl::EngineType::eCount) == 3 && uint32_t(sl::RenderAPI::eD3D11) == 0 &&
    uint32_t(sl::RenderAPI::eD3D12) == 1);
static_assert(sl::kFeatureCommon == UINT32_MAX);
static_assert(sizeof(sl::PCLState) == sizeof(rsf_slvk_sdk_pcl_state) &&
    alignof(sl::PCLState) == alignof(rsf_slvk_sdk_pcl_state));
static_assert(sl::PCLState::s_structType.data1 == 0xcfa32f9b && sl::PCLState::s_structType.data4[7] == 0xb5);
static_assert(sizeof(sl::DLSSOptions) == sizeof(rsf_vkdlss_options) &&
    alignof(sl::DLSSOptions) == alignof(rsf_vkdlss_options) &&
    __is_trivially_copyable(sl::DLSSOptions));
static_assert(sl::DLSSOptions::s_structType.data1 == 0x6ac826e4);
static_assert(sizeof(sl::DLSSOptimalSettings) == sizeof(rsf_vkdlss_optimal) &&
    alignof(sl::DLSSOptimalSettings) == alignof(rsf_vkdlss_optimal));
static_assert(sl::DLSSOptimalSettings::s_structType.data1 == 0xef1d0957);
static_assert(sizeof(sl::DLSSDOptions) == sizeof(rsf_sldlssd_options) &&
    alignof(sl::DLSSDOptions) == alignof(rsf_sldlssd_options));
static_assert(sl::DLSSDOptions::s_structType.data1 == 0x0ad87504 && sl::kFeatureDLSS_RR == 1001);
static_assert(uint32_t(sl::DLSSDNormalRoughnessMode::ePacked) == 1);
static_assert(uint32_t(sl::DLSSMode::eDLAA) == 6 && uint32_t(sl::DLSSMode::eMaxQuality) == 3 &&
    uint32_t(sl::DLSSMode::eBalanced) == 2 && uint32_t(sl::DLSSMode::eMaxPerformance) == 1 &&
    uint32_t(sl::DLSSMode::eUltraPerformance) == 4);

// The Streamline records inherit a nonempty base. Use the compiler's x64
// offsetof extension here to catch changes in that layout.
#if defined(__GNUC__)
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Winvalid-offsetof"
#endif
#if defined(__clang__) || defined(__GNUC__)
#define RSF_SL_FIELD_OFFSET(type, member) __builtin_offsetof(type, member)
#else
#define RSF_SL_FIELD_OFFSET(type, member) offsetof(type, member)
#endif
#define RSF_SL_OFFSET(native, wire, vendor, member) \
    static_assert(RSF_SL_FIELD_OFFSET(sl::native, vendor) == RSF_SL_FIELD_OFFSET(rsf_slvk_sdk_##wire, member))
RSF_SL_OFFSET(Preferences, preferences, showConsole, show_console);
RSF_SL_OFFSET(Preferences, preferences, logLevel, log_level);
RSF_SL_OFFSET(Preferences, preferences, pathsToPlugins, plugin_paths);
RSF_SL_OFFSET(Preferences, preferences, numPathsToPlugins, num_plugin_paths);
RSF_SL_OFFSET(Preferences, preferences, pathToLogsAndData, logs_path);
RSF_SL_OFFSET(Preferences, preferences, allocateCallback, allocate);
RSF_SL_OFFSET(Preferences, preferences, releaseCallback, release);
RSF_SL_OFFSET(Preferences, preferences, logMessageCallback, log);
RSF_SL_OFFSET(Preferences, preferences, flags, flags);
RSF_SL_OFFSET(Preferences, preferences, featuresToLoad, features);
RSF_SL_OFFSET(Preferences, preferences, numFeaturesToLoad, num_features);
RSF_SL_OFFSET(Preferences, preferences, applicationId, application_id);
RSF_SL_OFFSET(Preferences, preferences, engine, engine);
RSF_SL_OFFSET(Preferences, preferences, engineVersion, engine_version);
RSF_SL_OFFSET(Preferences, preferences, projectId, project);
RSF_SL_OFFSET(Preferences, preferences, renderAPI, render_api);
RSF_SL_OFFSET(Constants, constants, cameraViewToClip, view_to_clip);
RSF_SL_OFFSET(Constants, constants, clipToCameraView, clip_to_view);
RSF_SL_OFFSET(Constants, constants, clipToLensClip, clip_to_lens);
RSF_SL_OFFSET(Constants, constants, clipToPrevClip, clip_to_previous);
RSF_SL_OFFSET(Constants, constants, prevClipToClip, previous_to_clip);
RSF_SL_OFFSET(Constants, constants, jitterOffset, jitter);
RSF_SL_OFFSET(Constants, constants, mvecScale, motion_scale);
RSF_SL_OFFSET(Constants, constants, cameraPinholeOffset, pinhole);
RSF_SL_OFFSET(Constants, constants, cameraPos, position);
RSF_SL_OFFSET(Constants, constants, cameraUp, up);
RSF_SL_OFFSET(Constants, constants, cameraRight, right);
RSF_SL_OFFSET(Constants, constants, cameraFwd, forward);
RSF_SL_OFFSET(Constants, constants, cameraNear, near_plane);
RSF_SL_OFFSET(Constants, constants, cameraFar, far_plane);
RSF_SL_OFFSET(Constants, constants, cameraFOV, fov);
RSF_SL_OFFSET(Constants, constants, cameraAspectRatio, aspect);
RSF_SL_OFFSET(Constants, constants, motionVectorsInvalidValue, invalid_motion);
RSF_SL_OFFSET(Constants, constants, depthInverted, depth_inverted);
RSF_SL_OFFSET(Constants, constants, cameraMotionIncluded, motion_includes_camera);
RSF_SL_OFFSET(Constants, constants, motionVectors3D, motion_3d);
RSF_SL_OFFSET(Constants, constants, reset, reset);
RSF_SL_OFFSET(Constants, constants, orthographicProjection, orthographic);
RSF_SL_OFFSET(Constants, constants, motionVectorsDilated, motion_dilated);
RSF_SL_OFFSET(Constants, constants, motionVectorsJittered, motion_jittered);
RSF_SL_OFFSET(Constants, constants, minRelativeLinearDepthObjectSeparation, min_relative_depth_separation);
RSF_SL_OFFSET(Resource, resource, type, type);
RSF_SL_OFFSET(Resource, resource, native, image);
RSF_SL_OFFSET(Resource, resource, memory, memory);
RSF_SL_OFFSET(Resource, resource, view, view);
RSF_SL_OFFSET(Resource, resource, state, layout);
RSF_SL_OFFSET(Resource, resource, width, width);
RSF_SL_OFFSET(Resource, resource, height, height);
RSF_SL_OFFSET(Resource, resource, nativeFormat, format);
RSF_SL_OFFSET(Resource, resource, mipLevels, mips);
RSF_SL_OFFSET(Resource, resource, arrayLayers, layers);
RSF_SL_OFFSET(Resource, resource, gpuVirtualAddress, address);
RSF_SL_OFFSET(Resource, resource, flags, flags);
RSF_SL_OFFSET(Resource, resource, usage, usage);
RSF_SL_OFFSET(Resource, resource, internalFlags, internal_flags);
RSF_SL_OFFSET(Resource, resource, reserved, reserved);
RSF_SL_OFFSET(ResourceTag, tag, resource, resource);
RSF_SL_OFFSET(ResourceTag, tag, type, type);
RSF_SL_OFFSET(ResourceTag, tag, lifecycle, lifecycle);
RSF_SL_OFFSET(ResourceTag, tag, extent, top);
RSF_SL_OFFSET(ReflexOptions, reflex_options, mode, mode);
RSF_SL_OFFSET(ReflexOptions, reflex_options, frameLimitUs, interval_us);
RSF_SL_OFFSET(ReflexOptions, reflex_options, useMarkersToOptimize, optimize_markers);
RSF_SL_OFFSET(ReflexOptions, reflex_options, virtualKey, hotkey);
RSF_SL_OFFSET(ReflexOptions, reflex_options, idThread, thread_id);
RSF_SL_OFFSET(PCLOptions, pcl_options, virtualKey, hotkey);
RSF_SL_OFFSET(PCLOptions, pcl_options, idThread, thread_id);
RSF_SL_OFFSET(AdapterInfo, adapter, deviceLUID, luid);
RSF_SL_OFFSET(AdapterInfo, adapter, deviceLUIDSizeInBytes, luid_size);
RSF_SL_OFFSET(AdapterInfo, adapter, vkPhysicalDevice, physical_device);
RSF_SL_OFFSET(ReflexState, reflex_state, lowLatencyAvailable, low_latency_available);
RSF_SL_OFFSET(ReflexState, reflex_state, latencyReportAvailable, latency_report_available);
RSF_SL_OFFSET(ReflexState, reflex_state, statsWindowMessage, window_message);
RSF_SL_OFFSET(PCLState, pcl_state, statsWindowMessage, window_message);
RSF_SL_OFFSET(ReflexState, reflex_state, frameReport, reports);
RSF_SL_OFFSET(ReflexState, reflex_state, flashIndicatorDriverControlled, flash_indicator_driver_controlled);
RSF_SL_OFFSET(ReflexState, reflex_state, frameReport2, reports2);
RSF_SL_OFFSET(ReflexReport, reflex_report, frameID, frame_id);
RSF_SL_OFFSET(ReflexReport, reflex_report, inputSampleTime, input_sample);
RSF_SL_OFFSET(ReflexReport, reflex_report, simStartTime, simulation_start);
RSF_SL_OFFSET(ReflexReport, reflex_report, simEndTime, simulation_end);
RSF_SL_OFFSET(ReflexReport, reflex_report, renderSubmitStartTime, submit_start);
RSF_SL_OFFSET(ReflexReport, reflex_report, renderSubmitEndTime, submit_end);
RSF_SL_OFFSET(ReflexReport, reflex_report, presentStartTime, present_start);
RSF_SL_OFFSET(ReflexReport, reflex_report, presentEndTime, present_end);
RSF_SL_OFFSET(ReflexReport, reflex_report, driverStartTime, driver_start);
RSF_SL_OFFSET(ReflexReport, reflex_report, driverEndTime, driver_end);
RSF_SL_OFFSET(ReflexReport, reflex_report, osRenderQueueStartTime, queue_start);
RSF_SL_OFFSET(ReflexReport, reflex_report, osRenderQueueEndTime, queue_end);
RSF_SL_OFFSET(ReflexReport, reflex_report, gpuRenderStartTime, gpu_start);
RSF_SL_OFFSET(ReflexReport, reflex_report, gpuRenderEndTime, gpu_end);
RSF_SL_OFFSET(ReflexReport, reflex_report, gpuActiveRenderTimeUs, gpu_active_us);
RSF_SL_OFFSET(ReflexReport, reflex_report, gpuFrameTimeUs, gpu_frame_us);
RSF_SL_OFFSET(ReflexReport2, reflex_report2, cameraConstructedTime, camera_constructed);
RSF_SL_OFFSET(ReflexReport2, reflex_report2, crossAdapterCopyTimeUs, cross_adapter_copy_us);
RSF_SL_OFFSET(FeatureVersion, feature_version, versionSL, streamline);
RSF_SL_OFFSET(FeatureVersion, feature_version, versionNGX, ngx);
RSF_SL_OFFSET(FeatureRequirements, requirements, flags, flags);
RSF_SL_OFFSET(FeatureRequirements, requirements, maxNumCPUThreads, max_cpu_threads);
RSF_SL_OFFSET(FeatureRequirements, requirements, maxNumViewports, max_viewports);
RSF_SL_OFFSET(FeatureRequirements, requirements, numRequiredTags, num_required_tags);
RSF_SL_OFFSET(FeatureRequirements, requirements, requiredTags, required_tags);
RSF_SL_OFFSET(FeatureRequirements, requirements, osVersionDetected, os_detected);
RSF_SL_OFFSET(FeatureRequirements, requirements, osVersionRequired, os_required);
RSF_SL_OFFSET(FeatureRequirements, requirements, driverVersionDetected, driver_detected);
RSF_SL_OFFSET(FeatureRequirements, requirements, driverVersionRequired, driver_required);
RSF_SL_OFFSET(FeatureRequirements, requirements, vkNumComputeQueuesRequired, vk_compute_queues);
RSF_SL_OFFSET(FeatureRequirements, requirements, vkNumGraphicsQueuesRequired, vk_graphics_queues);
RSF_SL_OFFSET(FeatureRequirements, requirements, vkNumDeviceExtensions, vk_num_device_extensions);
RSF_SL_OFFSET(FeatureRequirements, requirements, vkDeviceExtensions, vk_device_extensions);
RSF_SL_OFFSET(FeatureRequirements, requirements, vkNumInstanceExtensions, vk_num_instance_extensions);
RSF_SL_OFFSET(FeatureRequirements, requirements, vkInstanceExtensions, vk_instance_extensions);
RSF_SL_OFFSET(FeatureRequirements, requirements, vkNumFeatures12, vk_num_features12);
RSF_SL_OFFSET(FeatureRequirements, requirements, vkFeatures12, vk_features12);
RSF_SL_OFFSET(FeatureRequirements, requirements, vkNumFeatures13, vk_num_features13);
RSF_SL_OFFSET(FeatureRequirements, requirements, vkFeatures13, vk_features13);
RSF_SL_OFFSET(FeatureRequirements, requirements, vkNumOpticalFlowQueuesRequired, vk_optical_flow_queues);
#define RSF_SL_SR(vendor, wire) \
    static_assert(RSF_SL_FIELD_OFFSET(sl::DLSSOptions, vendor) == RSF_SL_FIELD_OFFSET(rsf_vkdlss_options, wire))
RSF_SL_SR(mode, mode);
RSF_SL_SR(outputWidth, width);
RSF_SL_SR(outputHeight, height);
RSF_SL_SR(preExposure, pre_exposure);
RSF_SL_SR(exposureScale, exposure_scale);
RSF_SL_SR(colorBuffersHDR, hdr);
RSF_SL_SR(indicatorInvertAxisX, invert_x);
RSF_SL_SR(indicatorInvertAxisY, invert_y);
RSF_SL_SR(dlaaPreset, presets);
static_assert(RSF_SL_FIELD_OFFSET(sl::DLSSOptions, ultraQualityPreset) ==
    RSF_SL_FIELD_OFFSET(rsf_vkdlss_options, presets) + 5 * sizeof(uint32_t));
RSF_SL_SR(useAutoExposure, auto_exposure);
RSF_SL_SR(alphaUpscalingEnabled, alpha_upscaling);
#undef RSF_SL_SR
#define RSF_SL_RR(vendor, wire) \
    static_assert(RSF_SL_FIELD_OFFSET(sl::DLSSDOptions, vendor) == RSF_SL_FIELD_OFFSET(rsf_sldlssd_options, wire))
RSF_SL_RR(mode, mode);
RSF_SL_RR(preExposure, pre_exposure);
RSF_SL_RR(colorBuffersHDR, hdr);
RSF_SL_RR(normalRoughnessMode, roughness_mode);
RSF_SL_RR(worldToCameraView, world_to_view);
RSF_SL_RR(cameraViewToWorld, view_to_world);
RSF_SL_RR(alphaUpscalingEnabled, alpha_upscaling);
RSF_SL_RR(dlaaPreset, presets);
#undef RSF_SL_RR
static_assert(RSF_SL_FIELD_OFFSET(sl::DLSSOptimalSettings, optimalRenderWidth) ==
    RSF_SL_FIELD_OFFSET(rsf_vkdlss_optimal, width) &&
    RSF_SL_FIELD_OFFSET(sl::DLSSOptimalSettings, optimalRenderHeight) ==
    RSF_SL_FIELD_OFFSET(rsf_vkdlss_optimal, height));
static_assert(offsetof(sl::Extent, top) == 0 && offsetof(sl::Extent, left) == 4 &&
    offsetof(sl::Extent, width) == 8 && offsetof(sl::Extent, height) == 12);
#undef RSF_SL_OFFSET
#undef RSF_SL_FIELD_OFFSET
#if defined(__GNUC__)
#pragma GCC diagnostic pop
#endif
