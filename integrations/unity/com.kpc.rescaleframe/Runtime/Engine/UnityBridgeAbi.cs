// SPDX-License-Identifier: MIT
using System;
using System.Runtime.InteropServices;
using UnityEngine;

namespace ReScaleFrame.Engine
{
    internal static class UnityBridgeAbi
    {
        // RSF_UNITY_BRIDGE_ABI_VERSION and RSF_UNITY_NATIVE_ABI_VERSION in unity_bridge.h.
        internal const uint BridgeVersion = 2, NativeVersion = 5;
        // RSF_GAME_CAMERA_ABI_VERSION in game_frame.h.
        internal const uint CameraFrameVersion = 1;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct CameraFrame
    {
        internal uint Size, Version;
        internal Matrix4x4 Projection, InverseProjection, ViewToWorld, WorldToView, ClipToPrevious;
        internal Vector2 Jitter, PreviousJitter;
        internal uint RenderWidth, RenderHeight, OutputWidth, OutputHeight;
        internal float Near, Far, Fov;
        internal uint ReversedDepth, MotionJittered;
        internal float DeltaTime;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct Packet
    {
        internal uint Size, Version;
        internal ulong Session, Frame, View;
        internal uint Generation, Flags;
        internal IntPtr Color, Depth, Motion, Output;
        internal CameraFrame Camera;
        internal Matrix4x4 PreviousToClip;
    }

    // Mirrors RSF_UNITY_PACKET_* in unity_bridge.h.
    internal static class PacketFlags
    {
        internal const uint Reset = 1;       // history restarts at this frame
        internal const uint Probe = 2;       // camera constants only, no reconstruction requested
        internal const uint Window = 4;      // overlay event on the engine swapchain
        internal const uint Hudless = 8;     // completed scene colour before the UI draw
        internal const uint NoInputs = 16;   // depth or motion unusable, spatial fallback only
        internal const uint InputsOnly = 32; // depth and motion for generation, no reconstruction
        internal const uint ColorBottomUp = 64, DepthBottomUp = 128, MotionBottomUp = 256;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct Configuration
    {
        // EngineSpatial: the engine upscales spatially itself (no jitter, no history).
        internal uint Size, Version, Enabled, EngineSpatial, Quality, Generation;
        internal uint RenderWidth, RenderHeight, OutputWidth, OutputHeight;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct Api
    {
        internal uint Size, Version;
        internal ulong Session;
        internal IntPtr Log, Config, Enqueue, RenderEvent, ManagedState, CpuEvent, CpuFact;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct CpuFact
    {
        internal uint Size, Stage;
        internal ulong Session, Source, Timestamp, Frequency;
        internal uint Expected, Kinds, Message, EventVersion, Flags;
    }
}
