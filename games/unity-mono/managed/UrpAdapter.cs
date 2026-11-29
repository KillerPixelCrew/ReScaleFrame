// SPDX-License-Identifier: MIT
using System;
using System.Collections.Generic;
using System.Reflection;
using HarmonyLib;
using ReScaleFrame.Engine;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;
using UnityEngine.Rendering.RenderGraphModule;
using UnityEngine.Rendering.Universal;

namespace ReScaleFrame.Unity
{
    internal static class UrpAdapter
    {
        private sealed class ViewState
        {
            internal Matrix4x4 PreviousVp;
            internal Vector2 Jitter, PreviousJitter;
            internal int Frame = -1;
            internal uint Generation;
            internal int ReconstructedFrame = -1;
            internal CameraFrame SceneCamera;
        }
        private sealed class PassData
        {
            internal TextureHandle Color, Depth, Motion, Output, DisplayOutput;
            internal Packet Packet;
        }
        // The URP methods the adapter depends on, in the order Contracts() resolves them.
        private enum Site
        {
            UpdateResolution, InitializeStackedCamera, InitializeAdditionalCamera, JitterMatrix, RenderStp,
            PostProcessing, CreateCameraData, AfterRendering, AdaptivePerformance, ScreenSpaceUi,
            RecordRenderGraph, RenderPassInputs, CharacterMotion, DepthOfField, Count
        }
        private static readonly Dictionary<int, ViewState> views = new Dictionary<int, ViewState>();
        private static FieldInfo filter, scaling, antialiasing;
        private static AccessTools.FieldRef<UniversalCameraData, Matrix4x4> rawProjection;
        private static MethodInfo updateResolution;
        private static Action<UniversalResourceData, TextureHandle> setDepth;
        private static Func<ScriptableRenderer, object> frameDataGetter;
        private static Func<UniversalCameraData, bool> hdrOutputGetter;
        private static int overlayFrame = -1;
        private static int hudlessFrame = -1;
        private static object stpFilter, fsrFilter, upscaling;
        private static readonly object temporalAA = AntialiasingMode.TemporalAntiAliasing;
        // Render-graph pass callbacks are created once, not per pass per frame.
        private static readonly BaseRenderFunc<PassData, UnsafeGraphContext> executePass = Execute;
        private static readonly BaseRenderFunc<PassData, UnsafeGraphContext> overlayPass = ExecuteOverlay;
        // Reflection arguments for UpdateCameraResolution, reused while the size is unchanged.
        private static readonly object[] resolutionArguments = new object[3];
        private static Vector2Int resolutionValue;
        private static object resolutionBox;
        private static uint failures;
        private static uint jitterReports;
        private static uint lastOriginGeneration = uint.MaxValue;
        private static uint lastDofGeneration = uint.MaxValue;
        [ThreadStatic] private static bool inputScope;

        internal static void Install()
        {
            MethodInfo[] methods = Contracts();
            updateResolution = methods[(int)Site.UpdateResolution];
            Patch(methods[(int)Site.InitializeStackedCamera], postfix: nameof(StackedCamera));
            Patch(methods[(int)Site.InitializeAdditionalCamera], prefix: nameof(AdditionalCamera), finalizer: nameof(RestoreAdditionalCamera));
            Patch(methods[(int)Site.JitterMatrix], postfix: nameof(Jitter));
            Patch(methods[(int)Site.RenderStp], prefix: nameof(Reconstruct));
            Patch(methods[(int)Site.PostProcessing], prefix: nameof(Probe));
            Patch(methods[(int)Site.CreateCameraData], postfix: nameof(CameraCreated));
            Patch(methods[(int)Site.AfterRendering], postfix: nameof(Overlay));
            Patch(methods[(int)Site.AdaptivePerformance], postfix: nameof(AdaptiveCamera));
            Patch(methods[(int)Site.ScreenSpaceUi], prefix: nameof(Hudless));
            Patch(methods[(int)Site.RecordRenderGraph], prefix: nameof(InputScope), finalizer: nameof(RestoreInputScope));
            Patch(methods[(int)Site.RenderPassInputs], prefix: nameof(RequireMotion));
            Bootstrap.Harmony.Patch(methods[(int)Site.CharacterMotion], postfix: new HarmonyMethod(typeof(CharacterMotion), nameof(CharacterMotion.Record)));
            Patch(methods[(int)Site.DepthOfField], prefix: nameof(PrepareDofDepth), finalizer: nameof(RestoreDofDepth));
        }

        // Pure metadata preflight. Resolve the complete contract before installing any patch.
        internal static MethodInfo[] Contracts()
        {
            var pipeline = typeof(UniversalRenderPipeline);
            var camera = typeof(UniversalCameraData);
            var recorder = pipeline.Assembly.GetType("UnityEngine.Rendering.Universal.PostProcessPassRenderGraph", true);
            filter = RequireField(camera, "upscalingFilter");
            scaling = RequireField(camera, "imageScalingMode");
            rawProjection = AccessTools.FieldRefAccess<UniversalCameraData, Matrix4x4>(RequireField(camera, "m_ProjectionMatrix"));
            antialiasing = RequireField(camera, "antialiasing");
            frameDataGetter = (Func<ScriptableRenderer, object>)Delegate.CreateDelegate(
                typeof(Func<ScriptableRenderer, object>), RequireGetter(typeof(ScriptableRenderer), "frameData"));
            hdrOutputGetter = (Func<UniversalCameraData, bool>)Delegate.CreateDelegate(
                typeof(Func<UniversalCameraData, bool>), RequireGetter(camera, "isHDROutputActive"));
            stpFilter = Enum.Parse(filter.FieldType, "STP");
            fsrFilter = Enum.Parse(filter.FieldType, "FSR");
            upscaling = Enum.Parse(scaling.FieldType, "Upscaling");
            var methods = new MethodInfo[(int)Site.Count];
            methods[(int)Site.UpdateResolution] = RequireMethod(recorder, "UpdateCameraResolution", typeof(RenderGraph), camera, typeof(Vector2Int));
            methods[(int)Site.InitializeStackedCamera] = RequireMethod(pipeline, "InitializeStackedCameraData", typeof(Camera), typeof(UniversalAdditionalCameraData), camera);
            methods[(int)Site.InitializeAdditionalCamera] = RequireMethod(pipeline, "InitializeAdditionalCameraData", typeof(Camera), typeof(UniversalAdditionalCameraData), typeof(bool), typeof(bool), camera);
            var jitterFunc = typeof(TemporalAA).GetNestedType("JitterFunc", BindingFlags.NonPublic) ??
                throw new TypeLoadException(typeof(TemporalAA).FullName + "+JitterFunc is missing.");
            methods[(int)Site.JitterMatrix] = RequireMethod(typeof(TemporalAA), "CalculateJitterMatrix", camera, jitterFunc);
            methods[(int)Site.RenderStp] = RequireMethod(recorder, "RenderSTP", typeof(RenderGraph), typeof(UniversalResourceData), camera,
                typeof(TextureHandle).MakeByRefType(), typeof(TextureHandle).MakeByRefType());
            methods[(int)Site.PostProcessing] = RequireMethod(recorder, "RenderPostProcessingRenderGraph", typeof(RenderGraph), typeof(ContextContainer),
                typeof(TextureHandle).MakeByRefType(), typeof(TextureHandle).MakeByRefType(), typeof(TextureHandle).MakeByRefType(),
                typeof(TextureHandle).MakeByRefType(), typeof(bool), typeof(bool), typeof(bool));
            methods[(int)Site.CreateCameraData] = RequireMethod(pipeline, "CreateCameraData", typeof(ContextContainer), typeof(Camera), typeof(UniversalAdditionalCameraData));
            methods[(int)Site.AfterRendering] = RequireMethod(typeof(UniversalRenderer), "OnAfterRendering", typeof(RenderGraph), typeof(bool));
            methods[(int)Site.AdaptivePerformance] = RequireMethod(pipeline, "ApplyAdaptivePerformance", camera);
            methods[(int)Site.ScreenSpaceUi] = RequireMethod(pipeline.Assembly.GetType("UnityEngine.Rendering.Universal.DrawScreenSpaceUIPass", true),
                "RenderOverlay", typeof(RenderGraph), typeof(ContextContainer), typeof(TextureHandle).MakeByRefType(), typeof(TextureHandle).MakeByRefType());
            methods[(int)Site.RecordRenderGraph] = RequireMethod(typeof(UniversalRenderer), "OnRecordRenderGraph", typeof(RenderGraph), typeof(ScriptableRenderContext));
            methods[(int)Site.RenderPassInputs] = RequireMethod(typeof(UniversalRenderer), "GetRenderPassInputs", typeof(bool), typeof(bool), typeof(bool), typeof(bool),
                typeof(List<ScriptableRenderPass>), pipeline.Assembly.GetType("UnityEngine.Rendering.Universal.MotionVectorRenderPass", true));
            methods[(int)Site.CharacterMotion] = RequireMethod(pipeline.Assembly.GetType("UnityEngine.Rendering.Universal.MotionVectorRenderPass", true),
                "Render", typeof(RenderGraph), typeof(ContextContainer), typeof(TextureHandle), typeof(TextureHandle), typeof(TextureHandle));
            methods[(int)Site.DepthOfField] = RequireMethod(recorder, "RenderDoF", typeof(RenderGraph), typeof(UniversalResourceData), camera,
                typeof(TextureHandle).MakeByRefType(), typeof(TextureHandle).MakeByRefType());
            setDepth = (Action<UniversalResourceData, TextureHandle>)Delegate.CreateDelegate(typeof(Action<UniversalResourceData, TextureHandle>),
                RequireMethod(typeof(UniversalResourceData), "set_cameraDepthTexture", typeof(TextureHandle)));
            return methods;
        }

        private static FieldInfo RequireField(Type owner, string name) =>
            AccessTools.Field(owner, name) ?? throw new MissingFieldException(owner.FullName, name);
        private static MethodInfo RequireGetter(Type owner, string name) =>
            AccessTools.Property(owner, name)?.GetGetMethod(true) ?? throw new MissingMemberException(owner.FullName, name);
        private static MethodInfo RequireMethod(Type owner, string name, params Type[] arguments)
        {
            MethodInfo method = AccessTools.Method(owner, name, arguments);
            if (method == null || method.GetMethodBody() == null)
                throw new MissingMethodException(owner.FullName, name);
            return method;
        }
        private static void Patch(MethodInfo original, string prefix = null, string postfix = null, string finalizer = null)
        {
            var p = prefix == null ? null : new HarmonyMethod(typeof(UrpAdapter), prefix);
            var q = postfix == null ? null : new HarmonyMethod(typeof(UrpAdapter), postfix);
            var f = finalizer == null ? null : new HarmonyMethod(typeof(UrpAdapter), finalizer);
            Bootstrap.Harmony.Patch(original, prefix: p, postfix: q, finalizer: f);
            Native.Log("URP method matched: " + original.DeclaringType.FullName + "." + original.Name);
        }
        internal static Matrix4x4 RawProjection(UniversalCameraData data) => rawProjection(data);
        internal static bool Eligible(Camera camera, UniversalAdditionalCameraData additional = null)
        {
            return Bootstrap.OnMainThread && camera != null && camera == Camera.main &&
                camera.cameraType == CameraType.Game && camera.targetTexture == null &&
                !camera.orthographic && !camera.stereoEnabled && !camera.allowDynamicResolution &&
                camera.rect == new Rect(0, 0, 1, 1) && (additional == null ||
                    (additional.renderType == CameraRenderType.Base && additional.cameraStack.Count == 0 && additional.renderPostProcessing));
        }
        private static void InputScope(UniversalRenderer __instance, out bool __state)
        {
            __state = inputScope;
            var frame = (ContextContainer)frameDataGetter(__instance);
            inputScope = Eligible(frame.Get<UniversalCameraData>().camera);
        }
        private static Exception RestoreInputScope(bool __state, Exception __exception)
        {
            inputScope = __state; return __exception;
        }
        private static void RequireMotion(ref bool isTemporalAAEnabled)
        {
            // This argument is only the input planner's request. Camera AA and jitter policy
            // remain untouched; its existing true branch schedules depth and motion producers.
            if (inputScope) isTemporalAAEnabled = true;
        }
        private static void StackedCamera(Camera baseCamera, UniversalAdditionalCameraData baseAdditionalCameraData, UniversalCameraData cameraData)
        {
            using (var producer = Bootstrap.EnterProducer()) {
            if (!producer.Valid) return;
            if (!Eligible(baseCamera, baseAdditionalCameraData)) return;
            Configuration config = Native.Configuration(baseCamera);
            if (config.Enabled == 0 || config.RenderWidth == 0 || config.RenderHeight == 0) return;
            var descriptor = cameraData.cameraTargetDescriptor;
            descriptor.width = (int)config.RenderWidth; descriptor.height = (int)config.RenderHeight;
            descriptor.msaaSamples = 1; descriptor.useDynamicScale = false;
            cameraData.cameraTargetDescriptor = descriptor;
            cameraData.scaledWidth = descriptor.width; cameraData.scaledHeight = descriptor.height;
            // URP also truncates pixel dimensions multiplied by this scalar for intermediate buffers.
            // Keep those allocations at least as large as both exact vendor dimensions.
            cameraData.renderScale = Mathf.Max((config.RenderWidth + 0.01f) / config.OutputWidth,
                (config.RenderHeight + 0.01f) / config.OutputHeight);
            filter.SetValue(cameraData, config.EngineSpatial != 0 ? fsrFilter : stpFilter);
            scaling.SetValue(cameraData, upscaling);
            if (config.EngineSpatial == 0) antialiasing.SetValue(cameraData, temporalAA);
            }
        }
        private static void CameraCreated(Camera camera, UniversalAdditionalCameraData additionalCameraData, UniversalCameraData __result)
        {
            // CreateCameraData computes dimensions and MSAA again after InitializeStackedCameraData.
            // Commit the vendor's exact width/height after that computation, before any allocation.
            StackedCamera(camera, additionalCameraData, __result);
        }
        private static void AdaptiveCamera(UniversalCameraData cameraData)
        {
            cameraData.camera.TryGetComponent<UniversalAdditionalCameraData>(out var additional);
            StackedCamera(cameraData.camera, additional, cameraData);
        }
        private static void AdditionalCamera(Camera camera, UniversalAdditionalCameraData additionalCameraData, out AntialiasingMode? __state)
        {
            __state = null;
            using (var producer = Bootstrap.EnterProducer()) {
            if (!producer.Valid) return;
            if (!Eligible(camera, additionalCameraData)) return;
            Configuration config = Native.Configuration(camera);
            if (config.Enabled == 0 || config.EngineSpatial != 0 || additionalCameraData == null) return;
            __state = additionalCameraData.antialiasing;
            additionalCameraData.antialiasing = AntialiasingMode.TemporalAntiAliasing;
            }
        }
        private static Exception RestoreAdditionalCamera(UniversalAdditionalCameraData additionalCameraData, AntialiasingMode? __state, Exception __exception)
        {
            if (__state.HasValue && additionalCameraData != null) additionalCameraData.antialiasing = __state.Value;
            return __exception;
        }
        private static ViewState State(Camera camera)
        {
            int id = camera.GetInstanceID();
            if (!views.TryGetValue(id, out ViewState state))
            {
                if (views.Count >= 16) views.Clear();
                state = new ViewState(); views.Add(id, state);
            }
            return state;
        }
        private static void Jitter(UniversalCameraData cameraData, Matrix4x4 __result)
        {
            using (var producer = Bootstrap.EnterProducer()) {
            if (!producer.Valid) return;
            if (!Eligible(cameraData.camera)) return;
            ViewState state = State(cameraData.camera);
            state.Jitter = new Vector2(__result.m03 * cameraData.cameraTargetDescriptor.width * 0.5f,
                __result.m13 * cameraData.cameraTargetDescriptor.height * 0.5f);
            }
        }
        private static Packet Snapshot(UniversalCameraData data, bool probe)
        {
            var camera = data.camera;
            ViewState state = State(camera);
            Configuration config = Native.Configuration(camera);
            // Native reconstruction and FG use the row order of the final D3D12 backbuffer.
            // Execute reports the graph origins so normalization puts each input in this space.
            Matrix4x4 projection = GL.GetGPUProjectionMatrix(rawProjection(data), false);
            Matrix4x4 rasterProjection = GL.GetGPUProjectionMatrix(data.GetProjectionMatrix(), false);
            Matrix4x4 shift = rasterProjection * projection.inverse;
            // Measure the translation actually applied after Unity's GPU projection conversion.
            Vector2 rasterJitter = new Vector2(shift.m03 * data.cameraTargetDescriptor.width * 0.5f,
                -shift.m13 * data.cameraTargetDescriptor.height * 0.5f);
            if (!probe && jitterReports++ < 12) Native.Log("Unity raster jitter=" + rasterJitter + " projection jitter=" + state.Jitter);
            Matrix4x4 view = data.GetViewMatrix();
            Matrix4x4 vp = projection * view;
            bool reset = state.Frame != Time.frameCount - 1 || state.Generation != config.Generation;
            Matrix4x4 previous = reset ? vp : state.PreviousVp;
            var packet = new Packet {
                Size = Native.PacketSize, Version = UnityBridgeAbi.BridgeVersion, Session = Native.Api.Session,
                Frame = (ulong)(uint)Time.frameCount + 1, View = (ulong)(uint)camera.GetInstanceID(),
                Generation = config.Generation, Flags = probe ? PacketFlags.Probe : reset ? PacketFlags.Reset : 0u,
                Camera = new CameraFrame {
                    Size = Native.CameraFrameSize, Version = UnityBridgeAbi.CameraFrameVersion,
                    Projection = projection, InverseProjection = projection.inverse,
                    ViewToWorld = view.inverse, WorldToView = view, ClipToPrevious = previous * vp.inverse,
                    Jitter = rasterJitter, PreviousJitter = reset ? rasterJitter : state.PreviousJitter,
                    RenderWidth = (uint)data.cameraTargetDescriptor.width, RenderHeight = (uint)data.cameraTargetDescriptor.height,
                    OutputWidth = (uint)camera.pixelWidth, OutputHeight = (uint)camera.pixelHeight,
                    Near = camera.nearClipPlane, Far = camera.farClipPlane, Fov = camera.fieldOfView * Mathf.Deg2Rad,
                    ReversedDepth = SystemInfo.usesReversedZBuffer ? 1u : 0u, DeltaTime = Time.unscaledDeltaTime
                }, PreviousToClip = vp * previous.inverse
            };
            if (!probe) { state.Frame = Time.frameCount; state.Generation = config.Generation; state.PreviousVp = vp; state.PreviousJitter = rasterJitter; }
            return packet;
        }
        private static void Probe(object __instance, RenderGraph renderGraph, ContextContainer frameData, ref TextureHandle activeCameraColorTexture)
        {
            using (var producer = Bootstrap.EnterProducer()) {
            if (!producer.Valid) return;
            var camera = frameData.Get<UniversalCameraData>();
            if (!Eligible(camera.camera)) return;
            Configuration config = Native.Configuration(camera.camera);
            if (config.Enabled == 0 || config.EngineSpatial != 0) {
                var resources = frameData.Get<UniversalResourceData>();
                if (!resources.cameraDepthTexture.IsValid() || !resources.motionVectorColor.IsValid()) return;
                var packet = Snapshot(camera, false); packet.Flags |= PacketFlags.Probe | PacketFlags.InputsOnly;
                Record(renderGraph, packet, activeCameraColorTexture, resources.cameraDepthTexture, resources.motionVectorColor, default);
                return;
            }
            TextureHandle output = default;
            if (!Reconstruct(__instance, renderGraph, frameData.Get<UniversalResourceData>(), camera,
                ref activeCameraColorTexture, ref output)) {
                activeCameraColorTexture = output;
                State(camera.camera).ReconstructedFrame = Time.frameCount;
            }
            }
        }
        private static void Overlay(UniversalRenderer __instance, RenderGraph renderGraph)
        {
            using (var producer = Bootstrap.EnterProducer()) {
                if (!producer.Valid || overlayFrame == Time.frameCount) return;
                var frame = (ContextContainer)frameDataGetter(__instance);
                var camera = frame.Get<UniversalCameraData>();
                var resources = frame.Get<UniversalResourceData>();
                if (camera.camera.cameraType != CameraType.Game || camera.camera.targetTexture != null ||
                    !camera.resolveFinalTarget || !resources.backBufferColor.IsValid()) return;
                overlayFrame = Time.frameCount;
                Packet packet = Snapshot(camera, true); packet.Flags = PacketFlags.Window;
                using (var builder = renderGraph.AddUnsafePass<PassData>("ReScaleFrame overlay", out var pass)) {
                    pass.Packet = packet;
                    builder.UseTexture(resources.backBufferColor, AccessFlags.ReadWrite);
                    builder.AllowPassCulling(false); builder.AllowGlobalStateModification(true);
                    builder.SetRenderFunc<PassData>(overlayPass);
                }
            }
        }
        private static void Hudless(RenderGraph renderGraph, ContextContainer frameData, ref TextureHandle colorBuffer)
        {
            using (var producer = Bootstrap.EnterProducer()) {
                if (!producer.Valid || hudlessFrame == Time.frameCount || !colorBuffer.IsValid()) return;
                var camera = frameData.Get<UniversalCameraData>();
                if (!Eligible(camera.camera) || !camera.resolveFinalTarget || hdrOutputGetter(camera)) return;
                hudlessFrame = Time.frameCount;
                Packet packet = Snapshot(camera, true); packet.Flags = PacketFlags.Hudless | PacketFlags.Probe; // completed SDR colour, before the UI draw
                using (var builder = renderGraph.AddUnsafePass<PassData>("ReScaleFrame completed scene before UI", out var pass)) {
                    pass.Packet = packet; pass.Color = colorBuffer;
                    // The callback binds this target and records its native copy on Unity's list.
                    builder.UseTexture(colorBuffer, AccessFlags.ReadWrite);
                    builder.AllowPassCulling(false); builder.AllowGlobalStateModification(true);
                    builder.SetRenderFunc<PassData>(executePass);
                }
            }
        }
        private static bool Reconstruct(object __instance, RenderGraph renderGraph, UniversalResourceData resourceData,
            UniversalCameraData cameraData, ref TextureHandle source, ref TextureHandle destination)
        {
            using (var producer = Bootstrap.EnterProducer()) {
            if (!producer.Valid) return true;
            if (!Eligible(cameraData.camera)) return true;
            if (State(cameraData.camera).ReconstructedFrame == Time.frameCount) {
                destination = source;
                return false;
            }
            Configuration config = Native.Configuration(cameraData.camera);
            if (config.Enabled == 0 || config.EngineSpatial != 0 || !source.IsValid()) return true;
            try
            {
                TextureDesc descriptor = source.GetDescriptor(renderGraph);
                if (failures++ < 3) Native.Log("URP SR inputs: size=" + descriptor.sizeMode + " " + descriptor.width + "x" + descriptor.height +
                    " slices=" + descriptor.slices + " depth=" + resourceData.cameraDepthTexture.IsValid() + " motion=" + resourceData.motionVectorColor.IsValid() +
                    " before post-processing; DoF=" + VolumeManager.instance.stack.GetComponent<DepthOfField>().IsActive() +
                    " motionBlur=" + VolumeManager.instance.stack.GetComponent<MotionBlur>().IsActive());
                bool native = resourceData.cameraDepthTexture.IsValid() && resourceData.motionVectorColor.IsValid() &&
                    descriptor.slices == 1 && descriptor.dimension == TextureDimension.Tex2D;
                descriptor.sizeMode = TextureSizeMode.Explicit;
                descriptor.width = (int)config.OutputWidth; descriptor.height = (int)config.OutputHeight;
                descriptor.format = GraphicsFormat.R16G16B16A16_SFloat; descriptor.msaaSamples = MSAASamples.None;
                descriptor.enableRandomWrite = true; descriptor.useDynamicScale = false; descriptor.clearBuffer = false;
                descriptor.name = "ReScaleFrame reconstructed scene";
                TextureHandle output = renderGraph.CreateTexture(in descriptor);
                Packet packet = Snapshot(cameraData, false);
                if (!native) packet.Flags |= PacketFlags.NoInputs;
                UpdateResolution(__instance, renderGraph, cameraData, new Vector2Int(descriptor.width, descriptor.height));
                Record(renderGraph, packet, source, resourceData.cameraDepthTexture, resourceData.motionVectorColor, output);
                State(cameraData.camera).SceneCamera = packet.Camera;
                destination = output;
                return false;
            }
            catch (Exception error)
            {
                if (++failures <= 3) Native.Log("URP reconstruction refused; original STP retained: " + error);
                return true;
            }
            }
        }
        private static void UpdateResolution(object recorder, RenderGraph renderGraph, UniversalCameraData cameraData, Vector2Int size)
        {
            if (resolutionBox == null || resolutionValue != size) { resolutionValue = size; resolutionBox = size; }
            resolutionArguments[0] = renderGraph; resolutionArguments[1] = cameraData; resolutionArguments[2] = resolutionBox;
            try { updateResolution.Invoke(recorder, resolutionArguments); }
            finally { resolutionArguments[0] = resolutionArguments[1] = null; }
        }
        private static void Record(RenderGraph graph, Packet packet, TextureHandle color, TextureHandle depth, TextureHandle motion, TextureHandle output)
        {
            using (var builder = graph.AddUnsafePass<PassData>("ReScaleFrame native D3D12", out var pass))
            {
                pass.Packet = packet; pass.Color = color; pass.Depth = depth; pass.Motion = motion; pass.Output = output;
                builder.UseTexture(color, AccessFlags.Read);
                if (depth.IsValid()) builder.UseTexture(depth, AccessFlags.Read);
                if (motion.IsValid()) builder.UseTexture(motion, AccessFlags.Read);
                if (output.IsValid()) {
                    builder.UseTexture(output, AccessFlags.Write);
                    pass.DisplayOutput = builder.CreateTransientTexture(in output);
                }
                builder.AllowPassCulling(false); builder.AllowGlobalStateModification(true);
                builder.SetRenderFunc<PassData>(executePass);
            }
        }
        // Hands the packet to the native bridge and queues its render event. The event id is the
        // base event plus `eventOffset` (0 scene, 1 window, 2 pre-UI recording).
        private static bool Submit(UnsafeGraphContext context, ref Packet packet, int eventOffset)
        {
            IntPtr owned = Native.Enqueue(ref packet);
            if (owned == IntPtr.Zero) return false;
            context.cmd.IssuePluginEventAndData(Native.Api.RenderEvent, Native.rsf_unity_get_event_id() + eventOffset, owned);
            return true;
        }
        // Resolves the temporal inputs' native textures into the packet.
        private static bool BindTemporal(PassData pass, ref Packet packet)
        {
            RTHandle depth = pass.Depth, motion = pass.Motion;
            if (depth == null || depth.rt == null || motion == null || motion.rt == null) return false;
            packet.Depth = depth.rt.GetNativeTexturePtr(); packet.Motion = motion.rt.GetNativeTexturePtr();
            return true;
        }
        private static void Blit(UnsafeGraphContext context, RTHandle from, RTHandle to,
            uint width, uint height, Vector4 scaleBias, bool bilinear)
        {
            context.cmd.SetRenderTarget(to);
            context.cmd.SetViewport(new Rect(0, 0, width, height));
            Blitter.BlitTexture(CommandBufferHelpers.GetNativeCommandBuffer(context.cmd), from, scaleBias, 0, bilinear);
        }

        internal static Vector4 SourceRect(float widthRatio, float heightRatio, bool flip)
        {
            return new Vector4(widthRatio, flip ? -heightRatio : heightRatio, 0, flip ? heightRatio : 0);
        }

        // The spatial fill and native event share a destination. Read exactly that destination
        // on either side of the event, once per changed temporal plan.
        private static (ulong view, uint generation, uint width, uint height) sampledPlan;
        private sealed class OutputSample
        {
            internal ulong Frame;
            internal bool Queued;
            private ushort[] before, after;
            internal void Read(CommandBuffer cmd, RenderTexture output, bool first) {
                int width = Math.Min(output.width, 32), height = Math.Min(output.height, 32);
                cmd.RequestAsyncReadback(output, 0, (output.width-width)/2, width, (output.height-height)/2, height, 0, 1, request => {
                    using (var producer = Bootstrap.EnterProducer()) {
                        if (!producer.Valid) return;
                        if (request.hasError) { Native.Log("URP output readback failed frame=" + Frame); return; }
                        var pixels = request.GetData<ushort>().ToArray();
                        if (pixels.Length != width*height*4) return;
                        if (first) before = pixels; else after = pixels;
                        if (before == null || after == null) return;
                        int changed = 0;
                        for (int i = 0; i < pixels.Length; i += 4)
                            if (before[i] != after[i] || before[i+1] != after[i+1] || before[i+2] != after[i+2]) ++changed;
                        Native.Log($"URP output versus spatial fill frame={Frame} queued={Queued} changedRGB={changed}/{width*height}");
                    }
                });
            }
        }

        private sealed class DofDepthPass
        {
            internal TextureHandle Source, Destination, ActiveDepth;
            internal CameraFrame Camera;
            internal uint Generation;
        }

        // Both URP CoC shaders load depth at int2(uv * _SourceSize.xy). The source that
        // sets _SourceSize is now reconstructed colour. Give only this recorder a depth
        // texture in the same unjittered pixel grid, then restore the engine handle.
        private static void PrepareDofDepth(RenderGraph renderGraph, UniversalResourceData resourceData,
            UniversalCameraData cameraData, ref TextureHandle source, out TextureHandle? __state)
        {
            __state = null;
            using (var producer = Bootstrap.EnterProducer()) {
                if (!producer.Valid || !Eligible(cameraData.camera) || !source.IsValid()) return;
                var view = State(cameraData.camera);
                var original = resourceData.cameraDepthTexture;
                if (view.ReconstructedFrame != Time.frameCount || !original.IsValid()) return;
                var descriptor = source.GetDescriptor(renderGraph);
                if (descriptor.width != view.SceneCamera.OutputWidth || descriptor.height != view.SceneCamera.OutputHeight) return;
                descriptor.name = "ReScaleFrame depth for depth of field";
                descriptor.format = GraphicsFormat.R32_SFloat;
                descriptor.filterMode = FilterMode.Point;
                descriptor.enableRandomWrite = false;
                descriptor.clearBuffer = false;
                var aligned = renderGraph.CreateTexture(in descriptor);
                var depthInfo = renderGraph.GetRenderTargetInfo(original);
                using (var builder = renderGraph.AddUnsafePass<DofDepthPass>("ReScaleFrame depth for depth of field", out var pass)) {
                    pass.Source = original; pass.Destination = aligned; pass.Camera = view.SceneCamera; pass.Generation = view.Generation;
                    builder.UseTexture(original, AccessFlags.Read); builder.UseTexture(aligned, AccessFlags.Write);
                    if (depthInfo.width > view.SceneCamera.RenderWidth || depthInfo.height > view.SceneCamera.RenderHeight) {
                        // The point sampler must clamp at the active edge even when jitter steps onto padding.
                        descriptor.width = (int)view.SceneCamera.RenderWidth; descriptor.height = (int)view.SceneCamera.RenderHeight;
                        descriptor.name = "ReScaleFrame active DoF depth";
                        pass.ActiveDepth = builder.CreateTransientTexture(in descriptor);
                    }
                    builder.SetRenderFunc<DofDepthPass>(DrawDofDepth);
                }
                __state = original;
                setDepth(resourceData, aligned);
            }
        }

        private static Exception RestoreDofDepth(UniversalResourceData resourceData, TextureHandle? __state, Exception __exception)
        {
            if (__state.HasValue) setDepth(resourceData, __state.Value);
            return __exception;
        }

        internal static Vector4 SceneSampleRect(CameraFrame camera, int width, int height, bool sourceBottomUp, bool outputBottomUp)
        {
            var rect = SourceRect((float)camera.RenderWidth / width, (float)camera.RenderHeight / height, sourceBottomUp != outputBottomUp);
            rect.z = camera.Jitter.x / width;
            rect.w += (sourceBottomUp ? -camera.Jitter.y : camera.Jitter.y) / height;
            return rect;
        }

        private static void DrawDofDepth(DofDepthPass pass, UnsafeGraphContext context)
        {
            RTHandle source = pass.Source, destination = pass.Destination;
            var camera = pass.Camera;
            int allocationWidth = source.rt.width, allocationHeight = source.rt.height;
            if (pass.ActiveDepth.IsValid()) {
                RTHandle active = pass.ActiveDepth;
                Blit(context, source, active, camera.RenderWidth, camera.RenderHeight,
                    SourceRect((float)camera.RenderWidth / allocationWidth, (float)camera.RenderHeight / allocationHeight, false), false);
                source = active;
            }
            var rect = SceneSampleRect(camera, source.rt.width, source.rt.height,
                context.GetTextureUVOrigin(in pass.Source) == TextureUVOrigin.BottomLeft,
                context.GetTextureUVOrigin(in pass.Destination) == TextureUVOrigin.BottomLeft);
            // Point sampling preserves the original device depth at foreground discontinuities.
            Blit(context, source, destination, camera.OutputWidth, camera.OutputHeight, rect, false);
            if (lastDofGeneration != pass.Generation) {
                using (var producer = Bootstrap.EnterProducer()) {
                    if (!producer.Valid) return;
                    lastDofGeneration = pass.Generation;
                    Native.Log("URP DoF depth " + camera.RenderWidth + "x" + camera.RenderHeight +
                        " -> " + destination.rt.width + "x" + destination.rt.height +
                        " source allocation=" + allocationWidth + "x" + allocationHeight + " generation=" + pass.Generation);
                }
            }
        }
        private static void ExecuteOverlay(PassData data, UnsafeGraphContext context)
        {
            using (var scope = Bootstrap.EnterProducer()) {
                if (!scope.Valid) return;
                Packet copy = data.Packet;
                Submit(context, ref copy, 1);
            }
        }
        private static void Execute(PassData pass, UnsafeGraphContext context)
        {
            using (var producer = Bootstrap.EnterProducer()) {
            Packet packet = pass.Packet;
            if ((packet.Flags & PacketFlags.Hudless) != 0) {
                if (!producer.Valid || !pass.Color.IsValid()) return;
                RTHandle source = pass.Color;
                if (source == null) return;
                context.cmd.SetRenderTarget(source.nameID);
                if (source.rt != null) packet.Color = source.rt.GetNativeTexturePtr();
                Submit(context, ref packet, 2);
                return;
            }
            RTHandle color = pass.Color;
            if (color == null || color.rt == null) {
                if (++failures <= 6) Native.Log("Temporal inputs refused: source has no owned RenderTexture.");
                return;
            }
            bool colorBottomUp = context.GetTextureUVOrigin(in pass.Color) == TextureUVOrigin.BottomLeft;
            if (colorBottomUp) packet.Flags |= PacketFlags.ColorBottomUp;
            if (pass.Depth.IsValid() && context.GetTextureUVOrigin(in pass.Depth) == TextureUVOrigin.BottomLeft)
                packet.Flags |= PacketFlags.DepthBottomUp;
            if (pass.Motion.IsValid() && context.GetTextureUVOrigin(in pass.Motion) == TextureUVOrigin.BottomLeft)
                packet.Flags |= PacketFlags.MotionBottomUp;
            RTHandle graphOutput = null, vendorOutput = null;
            bool flipOutput = false;
            if ((packet.Flags & PacketFlags.Probe) == 0)
            {
                graphOutput = pass.Output;
                flipOutput = context.GetTextureUVOrigin(in pass.Output) == TextureUVOrigin.BottomLeft;
                vendorOutput = flipOutput ? (RTHandle)pass.DisplayOutput : graphOutput;
                // The event can decline after enqueue. Seed its actual destination before it runs.
                var sourceRect = SceneSampleRect(packet.Camera, color.rt.width, color.rt.height, colorBottomUp, false);
                Blit(context, color, vendorOutput, packet.Camera.OutputWidth, packet.Camera.OutputHeight, sourceRect, true);
                packet.Output = vendorOutput.rt.GetNativeTexturePtr();
            }
            if (producer.Valid && (packet.Flags & PacketFlags.NoInputs) == 0 && BindTemporal(pass, ref packet)) {
                packet.Color = color.rt.GetNativeTexturePtr();
                var plan = (packet.View, packet.Generation, packet.Camera.RenderWidth, packet.Camera.RenderHeight);
                OutputSample sample = null;
                var commands = CommandBufferHelpers.GetNativeCommandBuffer(context.cmd);
                if (vendorOutput != null && SystemInfo.supportsAsyncGPUReadback && !sampledPlan.Equals(plan)) {
                    sampledPlan = plan;
                    sample = new OutputSample { Frame = packet.Frame };
                    sample.Read(commands, vendorOutput.rt, true);
                }
                bool queued = Submit(context, ref packet, 0);
                if (sample != null) { sample.Queued = queued; sample.Read(commands, vendorOutput.rt, false); }
                if (lastOriginGeneration != packet.Generation) {
                    lastOriginGeneration = packet.Generation;
                    Native.Log("URP temporal rows frame=" + packet.Frame + " generation=" + packet.Generation +
                        " bottomUp(color,depth,motion,return)=" + colorBottomUp + "," +
                        ((packet.Flags & PacketFlags.DepthBottomUp) != 0) + "," +
                        ((packet.Flags & PacketFlags.MotionBottomUp) != 0) + "," + flipOutput +
                        " render=" + packet.Camera.RenderWidth + "x" + packet.Camera.RenderHeight +
                        " source=" + color.rt.width + "x" + color.rt.height);
                }
            }
            if (flipOutput)
                Blit(context, vendorOutput, graphOutput, packet.Camera.OutputWidth, packet.Camera.OutputHeight,
                    SourceRect(1, 1, true), false);
            }
        }
        internal static void Clear()
        {
            CharacterMotion.Clear();
            sampledPlan = default;
            lastOriginGeneration = uint.MaxValue;
            lastDofGeneration = uint.MaxValue;
            views.Clear(); failures = jitterReports = 0; overlayFrame = hudlessFrame = -1;
            Native.ResetConfiguration();
        }
    }
}
