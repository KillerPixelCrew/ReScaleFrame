// SPDX-License-Identifier: MIT
using System;
using System.Runtime.InteropServices;
using System.Runtime.CompilerServices;
using HarmonyLib;
using ReScaleFrame.Engine;
using ReScaleFrame.Unity;
using UnityEngine.Rendering;
using UnityEngine.Rendering.RenderGraphModule;
using UnityEngine.Experimental.Rendering;

internal static class Program
{
    public static int Run() => Main();
    [MethodImpl(MethodImplOptions.NoInlining)] private static int Original(int value) => value + 1;
    private static void Result(ref int __result) => __result *= 2;
    private static void ImportedBackbufferSnapshot()
    {
        // Exercise the shipped registry's imported-backbuffer branch without creating a Unity
        // graphics device. Only graph/resource metadata is populated; no renderer is simulated.
        var fields = System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
        var assembly = typeof(RenderGraph).Assembly;
        var registryType = assembly.GetType("UnityEngine.Rendering.RenderGraphModule.RenderGraphResourceRegistry", true);
        var dataType = registryType.GetNestedType("RenderGraphResourcesData", System.Reflection.BindingFlags.NonPublic);
#pragma warning disable SYSLIB0050
        var registry = System.Runtime.Serialization.FormatterServices.GetUninitializedObject(registryType);
        var graph = (RenderGraph)System.Runtime.Serialization.FormatterServices.GetUninitializedObject(typeof(RenderGraph));
        var target = (RTHandle)System.Runtime.Serialization.FormatterServices.GetUninitializedObject(typeof(RTHandle));
#pragma warning restore SYSLIB0050
        typeof(RTHandle).GetField("m_NameID", fields).SetValue(target, new RenderTargetIdentifier(BuiltinRenderTextureType.CameraTarget));
        var textureType = assembly.GetType("UnityEngine.Rendering.RenderGraphModule.TextureResource", true);
        var texture = Activator.CreateInstance(textureType, true);
        textureType.GetField("imported", fields).SetValue(texture, true);
        textureType.GetField("validDesc", fields).SetValue(texture, false);
        textureType.GetField("graphicsResource", fields).SetValue(texture, target);
        textureType.GetField("desc", fields).SetValue(texture, new TextureDesc(1920, 1200) { format = GraphicsFormat.B8G8R8A8_UNorm });
        var data = Activator.CreateInstance(dataType, true);
        var resources = dataType.GetField("resourceArray", fields).GetValue(data);
        resources.GetType().GetMethod("Resize").Invoke(resources, new object[] { 2, true });
        ((Array)resources.GetType().GetField("m_Array", fields).GetValue(resources)).SetValue(texture, 1);
        var allData = Array.CreateInstance(dataType, 3); allData.SetValue(data, 0);
        registryType.GetField("m_RenderGraphResources", fields).SetValue(registry, allData);
        typeof(RenderGraph).GetField("m_Resources", fields).SetValue(graph, registry);
        var handle = (TextureHandle)Activator.CreateInstance(typeof(TextureHandle), fields, null, new object[] { 1, false, true }, null);
        bool rejected = false;
        try { graph.GetTextureDesc(handle); } catch (ArgumentException) { rejected = true; }
        if (!rejected) throw new InvalidOperationException("Shipped imported backbuffer must reject GetTextureDesc.");
        if (Type.GetType("Mono.Runtime") != null) {
            Console.WriteLine("PASS: shipped imported backbuffer rejects GetTextureDesc.");
            Console.WriteLine("SKIP: supported render-target lookup needs Unity native Object calls unavailable in standalone Mono.");
            return;
        }
        var info = graph.GetRenderTargetInfo(handle);
        if (info.width != 1920 || info.height != 1200 || info.format != GraphicsFormat.B8G8R8A8_UNorm)
            throw new InvalidOperationException("Imported metadata differs from its declared render target.");
        Console.WriteLine("PASS: imported backbuffer descriptor is invalid; its declared metadata is readable but is not a native copy source.");
    }
    private struct UpdateInputManager { }
    private struct NewInputUpdate { }
    private static void InputLoopContract() {
        var seen = new System.Collections.Generic.List<int>();
        var loop = new UnityEngine.LowLevel.PlayerLoopSystem { subSystemList = new[] {
            new UnityEngine.LowLevel.PlayerLoopSystem { type = typeof(UnityEngine.PlayerLoop.EarlyUpdate), subSystemList = new[] {
                new UnityEngine.LowLevel.PlayerLoopSystem { type = typeof(UpdateInputManager), updateDelegate = () => seen.Add(2) },
                new UnityEngine.LowLevel.PlayerLoopSystem { type = typeof(NewInputUpdate), updateDelegate = () => seen.Add(3) } } },
            new UnityEngine.LowLevel.PlayerLoopSystem { type = typeof(UnityEngine.PlayerLoop.PreLateUpdate), updateDelegate = () => seen.Add(5) },
            // PostLateUpdate records and queues the frame's rendering; the frame ends after it.
            new UnityEngine.LowLevel.PlayerLoopSystem { type = typeof(UnityEngine.PlayerLoop.PostLateUpdate), updateDelegate = () => seen.Add(7) } } };
        UnityEngine.LowLevel.PlayerLoopSystem.UpdateFunction begin = () => seen.Add(1), received = () => seen.Add(4),
            simulated = () => seen.Add(6), finished = () => seen.Add(8);
        loop = ReScaleFrame.Engine.InputLoop.Plan(loop, begin, received, simulated, finished);
        loop = ReScaleFrame.Engine.InputLoop.Plan(loop, begin, received, simulated, finished);
        if (!ReScaleFrame.Engine.InputLoop.PollBoundaryAvailable) throw new InvalidOperationException("Real input phases were not found.");
        Action<UnityEngine.LowLevel.PlayerLoopSystem> run = null;
        run = node => { node.updateDelegate?.Invoke(); foreach (var child in node.subSystemList ?? Array.Empty<UnityEngine.LowLevel.PlayerLoopSystem>()) run(child); };
        run(loop);
        if (string.Join(",",seen) != "1,2,3,4,5,6,7,8") throw new InvalidOperationException("Input loop duplicated or misplaced a boundary.");
        seen.Clear(); run(ReScaleFrame.Engine.InputLoop.Remove(loop));
        if (string.Join(",",seen) != "2,3,5,7") throw new InvalidOperationException("Input cleanup removed engine delegates.");
        var missing = new UnityEngine.LowLevel.PlayerLoopSystem { subSystemList = new[] { new UnityEngine.LowLevel.PlayerLoopSystem { type = typeof(UnityEngine.PlayerLoop.EarlyUpdate) } } };
        ReScaleFrame.Engine.InputLoop.Plan(missing, begin, received, simulated, finished);
        if (ReScaleFrame.Engine.InputLoop.PollBoundaryAvailable) throw new InvalidOperationException("Missing input phase was reported as measured.");
        Console.WriteLine("PASS: real input phase insertion, idempotence, cleanup and missing-phase reporting.");
    }
    private static int Main()
    {
        try
        {
            if (Marshal.SizeOf<CameraFrame>() != 384 || Marshal.SizeOf<Packet>() != 520 ||
                Marshal.SizeOf<Api>() != 72 || Marshal.SizeOf<CpuFact>() != 64 || Marshal.SizeOf<Configuration>() != 40 ||
                Marshal.OffsetOf<Packet>(nameof(Packet.Camera)).ToInt32() != 72)
                throw new InvalidOperationException("Managed/native packet layout differs.");
            InputLoopContract();
            var flipped = UrpAdapter.SourceRect(0.75f, 0.5f, true);
            if (flipped.x != 0.75f || flipped.y != -0.5f || flipped.w != 0.5f)
                throw new InvalidOperationException("The flipped active rectangle must end at its own last row.");
            var camera = new CameraFrame { RenderWidth = 853, RenderHeight = 533, Jitter = new UnityEngine.Vector2(0.25f, -0.375f) };
            foreach (bool sourceUp in new[] { false, true })
            foreach (bool outputUp in new[] { false, true }) {
                var rect = UrpAdapter.SceneSampleRect(camera, 854, 534, sourceUp, outputUp);
                const float u = 0.7f, v = 0.3f;
                float srcX = (u * rect.x + rect.z) * 854;
                float srcY = ((outputUp ? 1 - v : v) * rect.y + rect.w) * 534;
                float displayY = sourceUp ? 533 - srcY : srcY;
                if (Math.Abs(srcX - (u * 853 + 0.25f)) > 0.0001f ||
                    Math.Abs(displayY - (v * 533 - 0.375f)) > 0.0001f)
                    throw new InvalidOperationException("DoF depth samples must follow colour's active rectangle and raster jitter.");
            }
            var methods = UrpAdapter.Contracts();
            if (methods.Length != 14) throw new InvalidOperationException("Incomplete URP contract.");
            foreach (var method in methods) Console.WriteLine("Matched " + method.DeclaringType.FullName + "." + method.Name);
            ImportedBackbufferSnapshot();
            // Invalid graph targets cannot queue a native capture callback. Imported targets
            // use the native recording event and need no managed RenderTexture.
            var flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static;
            var bootstrapState = typeof(Bootstrap).GetField("state", flags);
            int previousState = (int)bootstrapState.GetValue(null);
            var previousEnqueue = Native.Enqueue;
            int importedPackets = 0;
            try {
                bootstrapState.SetValue(null, 2);
                Native.Enqueue = (ref Packet packet) => {
                    if (packet.Flags != (PacketFlags.Hudless | PacketFlags.Probe) || packet.Color != IntPtr.Zero) throw new InvalidOperationException("Imported-buffer packet changed.");
                    ++importedPackets; return IntPtr.Zero;
                };
                var passType = typeof(UrpAdapter).GetNestedType("PassData", System.Reflection.BindingFlags.NonPublic);
                var pass = Activator.CreateInstance(passType, true);
                passType.GetField("Packet", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance)
                    .SetValue(pass, new Packet { Flags = PacketFlags.Hudless | PacketFlags.Probe });
                var execute = typeof(UrpAdapter).GetMethod("Execute", flags);
                execute.Invoke(null, new[] { pass, Activator.CreateInstance(execute.GetParameters()[1].ParameterType) });
                if (importedPackets != 0) throw new InvalidOperationException("HUD-less work without a valid graph target reached native recording.");
            }
            finally { Native.Enqueue = previousEnqueue; bootstrapState.SetValue(null, previousState); }
            Console.WriteLine("PASS: HUD-less work requires a valid graph target before native recording.");
            if (Type.GetType("Mono.Runtime") == null)
            {
                Console.WriteLine("PASS: layout and shipped URP metadata. Run the Mono fixture to exercise the deployed Harmony assembly.");
                return 0;
            }
            // Exercise the deployed fat Harmony assembly in Mono, not the CoreCLR reference facade.
            const string owner = "org.killerpixelcrew.rescaleframe.contract-test";
            var harmony = new Harmony(owner);
            var dof = Array.Find(methods, method => method.Name == "RenderDoF") ??
                throw new MissingMethodException("URP RenderDoF");
            harmony.Patch(dof, prefix: new HarmonyMethod(typeof(UrpAdapter), "PrepareDofDepth"),
                finalizer: new HarmonyMethod(typeof(UrpAdapter), "RestoreDofDepth"));
            if (!Harmony.GetPatchInfo(dof).Owners.Contains(owner))
                throw new InvalidOperationException("DoF recorder patch did not bind.");
            harmony.Patch(typeof(Program).GetMethod(nameof(Original), System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static),
                postfix: new HarmonyMethod(typeof(Program), nameof(Result)));
            if (Original(3) != 8) throw new InvalidOperationException("Harmony patch did not execute.");
            harmony.UnpatchAll(owner);
            if (Original(3) != 4) throw new InvalidOperationException("Harmony cleanup failed.");
            Console.WriteLine("PASS: packet layout, complete shipped URP contract, Harmony patch and cleanup. No Unity render execution.");
            return 0;
        }
        catch (Exception error) { Console.Error.WriteLine(error); return 1; }
    }
}
