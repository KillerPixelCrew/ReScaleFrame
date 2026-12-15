// SPDX-License-Identifier: MIT
using System;
using System.Runtime.InteropServices;
using ReScaleFrame.Engine;
using UnityEngine;

namespace ReScaleFrame.Unity
{
    internal static class Native
    {
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)] internal delegate void LogDelegate([MarshalAs(UnmanagedType.LPStr)] string message);
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)] internal delegate int ConfigDelegate(uint width, uint height, ref Configuration config);
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)] internal delegate IntPtr EnqueueDelegate(ref Packet packet);
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)] internal delegate void StateDelegate(uint state);
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)] internal delegate void FactDelegate(ref CpuFact fact);
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)] internal delegate void CpuDelegate(uint stage, ulong frame);
        private static readonly int ApiSize = Marshal.SizeOf<Api>();
        internal static readonly uint PacketSize = (uint)Marshal.SizeOf<Packet>();
        internal static readonly uint CameraFrameSize = (uint)Marshal.SizeOf<CameraFrame>();
        private static readonly uint ConfigurationSize = (uint)Marshal.SizeOf<Configuration>();
        internal static Api Api;
        internal static LogDelegate Log;
        internal static ConfigDelegate GetConfig;
        internal static EnqueueDelegate Enqueue;
        internal static StateDelegate ReportState;
        internal static CpuDelegate ReportCpu;
        internal static FactDelegate ReportFact;
        internal static void InputFact(ulong frame, uint kinds) {
            if (ReportFact == null || kinds == 0) return;
            var fact = new CpuFact {Size=(uint)Marshal.SizeOf<CpuFact>(),Stage=5,Session=Api.Session,Source=frame,
                Timestamp=(ulong)System.Diagnostics.Stopwatch.GetTimestamp(),Frequency=(ulong)System.Diagnostics.Stopwatch.Frequency,
                Kinds=kinds,EventVersion=1,Flags=1};
            ReportFact(ref fact);
        }

        // Resolve through Unity's native-plugin loader so UnityPluginLoad receives its registry.
        [DllImport("ReScaleFrame.Game.UnityMono.dll", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr rsf_unity_get_render_event();
        [DllImport("ReScaleFrame.Game.UnityMono.dll", CallingConvention = CallingConvention.Cdecl)]
        internal static extern int rsf_unity_get_event_id();

        internal static void Initialize(IntPtr address)
        {
            Api = Marshal.PtrToStructure<Api>(address);
            if (Api.Size != ApiSize || Api.Version != UnityBridgeAbi.NativeVersion || Api.Session == 0 ||
                Api.Log == IntPtr.Zero || Api.Config == IntPtr.Zero || Api.Enqueue == IntPtr.Zero)
                throw new InvalidOperationException("Unity native bridge ABI mismatch.");
            Log = Marshal.GetDelegateForFunctionPointer<LogDelegate>(Api.Log);
            GetConfig = Marshal.GetDelegateForFunctionPointer<ConfigDelegate>(Api.Config);
            Enqueue = Marshal.GetDelegateForFunctionPointer<EnqueueDelegate>(Api.Enqueue);
            ReportState = Marshal.GetDelegateForFunctionPointer<StateDelegate>(Api.ManagedState);
            ReportCpu = Api.CpuEvent == IntPtr.Zero ? null : Marshal.GetDelegateForFunctionPointer<CpuDelegate>(Api.CpuEvent);
            ReportFact = Api.CpuFact == IntPtr.Zero ? null : Marshal.GetDelegateForFunctionPointer<FactDelegate>(Api.CpuFact);
        }

        private static Configuration cached;
        private static int cachedFrame = -1;
        private static uint cachedWidth, cachedHeight;
        private static int configReports;

        // Each frame several patched stages ask for the configuration. Sample it once per frame and
        // camera size, so every stage of a frame agrees and the P/Invoke and its native lock are paid once.
        internal static Configuration Configuration(Camera camera)
        {
            uint width = (uint)camera.pixelWidth, height = (uint)camera.pixelHeight;
            int frame = Time.frameCount;
            if (frame == cachedFrame && width == cachedWidth && height == cachedHeight) return cached;
            var config = new Configuration { Size = ConfigurationSize, Version = UnityBridgeAbi.BridgeVersion };
            if (GetConfig(width, height, ref config) == 0)
                config.Enabled = 0;
            if (cachedFrame < 0 || config.Generation != cached.Generation || config.Enabled != cached.Enabled ||
                config.EngineSpatial != cached.EngineSpatial || config.RenderWidth != cached.RenderWidth ||
                config.RenderHeight != cached.RenderHeight || cachedWidth != width || cachedHeight != height) configReports = 3;
            if (configReports > 0) {
                --configReports;
                Log($"URP configuration frame={frame + 1} view={camera.GetInstanceID()} generation={config.Generation} " +
                    $"enabled={config.Enabled} engineSpatial={config.EngineSpatial} quality={config.Quality} " +
                    $"render={config.RenderWidth}x{config.RenderHeight} output={width}x{height}");
            }
            cached = config; cachedFrame = frame; cachedWidth = width; cachedHeight = height;
            return config;
        }

        internal static void ResetConfiguration() { cachedFrame = -1; }
    }
}
