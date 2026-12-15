// SPDX-License-Identifier: MIT
// Standalone, offscreen experiment. Build against the NGX SDK and Windows SDK.
// Place the executable, RSF Runtime, and the Streamline runtime DLLs in a scratch directory.
#include <d3d12.h>
#include <dxgi1_4.h>
#include <nvsdk_ngx_helpers_dlssg_d3d.h>
#include <rescaleframe/streamline_host.h>
#include <windows.h>
#include <wrl/client.h>

#include <array>
#include <atomic>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <limits>
#include <stdexcept>
#include <string>
#include <vector>

using Microsoft::WRL::ComPtr;
namespace fs = std::filesystem;
constexpr unsigned width = 1280, height = 720;
constexpr auto shaderRead = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

void require(bool ok, const char *operation) {
    if (!ok)
        throw std::runtime_error(operation);
}

void ngx(NVSDK_NGX_Result result, const char *operation) {
    if (result != NVSDK_NGX_Result_Success) {
        std::fprintf(stderr, "%s returned 0x%x\n", operation, unsigned(result));
        throw std::runtime_error(operation);
    }
}

struct Device {
    ComPtr<IDXGIAdapter1> adapter;
    ComPtr<ID3D12Device> device;
    ComPtr<ID3D12CommandQueue> queue;
    ComPtr<ID3D12CommandAllocator> allocator;
    ComPtr<ID3D12GraphicsCommandList> list;
    ComPtr<ID3D12Fence> fence;
    HANDLE completion{};
    UINT64 value{};

    Device() {
        ComPtr<IDXGIFactory4> factory;
        require(SUCCEEDED(CreateDXGIFactory1(IID_PPV_ARGS(&factory))), "DXGI factory");
        for (UINT i = 0; factory->EnumAdapters1(i, &adapter) == S_OK; ++i) {
            DXGI_ADAPTER_DESC1 desc{};
            if (SUCCEEDED(adapter->GetDesc1(&desc)) && desc.VendorId == 0x10de)
                break;
            adapter.Reset();
        }
        require(adapter && SUCCEEDED(D3D12CreateDevice(adapter.Get(), D3D_FEATURE_LEVEL_12_0,
                                                       IID_PPV_ARGS(&device))),
                "NVIDIA D3D12 adapter");
        D3D12_COMMAND_QUEUE_DESC desc{};
        require(SUCCEEDED(device->CreateCommandQueue(&desc, IID_PPV_ARGS(&queue))), "queue");
        require(SUCCEEDED(
                    device->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT, IID_PPV_ARGS(&allocator))),
                "allocator");
        require(SUCCEEDED(device->CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, allocator.Get(),
                                                    nullptr, IID_PPV_ARGS(&list))),
                "list");
        require(SUCCEEDED(device->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence))), "fence");
        completion = CreateEventW(nullptr, FALSE, FALSE, nullptr);
        require(completion != nullptr, "event");
    }
    ~Device() { CloseHandle(completion); }

    void submit() {
        require(SUCCEEDED(list->Close()), "close");
        ID3D12CommandList *lists[] = {list.Get()};
        queue->ExecuteCommandLists(1, lists);
        require(SUCCEEDED(queue->Signal(fence.Get(), ++value)) &&
                    SUCCEEDED(fence->SetEventOnCompletion(value, completion)) &&
                    WaitForSingleObject(completion, 10000) == WAIT_OBJECT_0 &&
                    fence->GetCompletedValue() != UINT64_MAX,
                "D3D12 completion");
        require(SUCCEEDED(allocator->Reset()) && SUCCEEDED(list->Reset(allocator.Get(), nullptr)), "reset");
    }
    ComPtr<ID3D12Resource> create(DXGI_FORMAT format, D3D12_HEAP_TYPE heapType, UINT64 bufferBytes,
                                  D3D12_RESOURCE_STATES state) {
        D3D12_RESOURCE_DESC desc{};
        desc.Dimension = bufferBytes ? D3D12_RESOURCE_DIMENSION_BUFFER : D3D12_RESOURCE_DIMENSION_TEXTURE2D;
        desc.Width = bufferBytes ? bufferBytes : width;
        desc.Height = bufferBytes ? 1 : height;
        desc.DepthOrArraySize = desc.MipLevels = 1;
        desc.SampleDesc.Count = 1;
        desc.Layout = bufferBytes ? D3D12_TEXTURE_LAYOUT_ROW_MAJOR : D3D12_TEXTURE_LAYOUT_UNKNOWN;
        desc.Format = format;
        desc.Flags = bufferBytes ? D3D12_RESOURCE_FLAG_NONE : D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        D3D12_HEAP_PROPERTIES heap{};
        heap.Type = heapType;
        ComPtr<ID3D12Resource> resource;
        require(SUCCEEDED(device->CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, nullptr,
                                                          IID_PPV_ARGS(&resource))),
                "texture or staging buffer");
        return resource;
    }
};

struct Texture {
    ComPtr<ID3D12Resource> texture, staging;
    D3D12_TEXTURE_COPY_LOCATION gpu{}, cpu{};
    void *map{};
    bool output;

    Texture(Device &device, DXGI_FORMAT format, unsigned bytesPerPixel, bool readback = false)
        : output(readback) {
        unsigned pitch = width * bytesPerPixel;
        require(pitch % D3D12_TEXTURE_DATA_PITCH_ALIGNMENT == 0, "fixture row pitch");
        texture = device.create(format, D3D12_HEAP_TYPE_DEFAULT, 0,
                                output ? D3D12_RESOURCE_STATE_UNORDERED_ACCESS : shaderRead);
        staging =
            device.create(DXGI_FORMAT_UNKNOWN, output ? D3D12_HEAP_TYPE_READBACK : D3D12_HEAP_TYPE_UPLOAD,
                          UINT64(pitch) * height,
                          output ? D3D12_RESOURCE_STATE_COPY_DEST : D3D12_RESOURCE_STATE_GENERIC_READ);
        gpu.pResource = texture.Get();
        gpu.Type = D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX;
        cpu.pResource = staging.Get();
        cpu.Type = D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT;
        cpu.PlacedFootprint.Footprint = {format, width, height, 1, pitch};
        require(SUCCEEDED(staging->Map(0, nullptr, &map)), "map");
    }
    ~Texture() { staging->Unmap(0, nullptr); }

    void copy(Device &d) {
        D3D12_RESOURCE_BARRIER barrier{};
        barrier.Transition = {texture.Get(), D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                              output ? D3D12_RESOURCE_STATE_UNORDERED_ACCESS : shaderRead,
                              output ? D3D12_RESOURCE_STATE_COPY_SOURCE : D3D12_RESOURCE_STATE_COPY_DEST};
        d.list->ResourceBarrier(1, &barrier);
        d.list->CopyTextureRegion(output ? &cpu : &gpu, 0, 0, 0, output ? &gpu : &cpu, nullptr);
        std::swap(barrier.Transition.StateBefore, barrier.Transition.StateAfter);
        d.list->ResourceBarrier(1, &barrier);
    }
};

// This test changes only CUDA program data in its own already-initialized process.
// Preserve descriptor sizes, entry names, and all other provider registrations.
struct Program {
    const char *name;
    const void *data;
    uint32_t size, padding;
    const char *entry;
    uintptr_t tail[2];
};
static_assert(sizeof(Program) == 48);

bool readable(const void *p, size_t bytes) {
    MEMORY_BASIC_INFORMATION info{};
    return VirtualQuery(p, &info, sizeof(info)) && info.State == MEM_COMMIT &&
           !(info.Protect & (PAGE_GUARD | PAGE_NOACCESS)) &&
           uintptr_t(p) - uintptr_t(info.BaseAddress) <= info.RegionSize &&
           bytes <= info.RegionSize - (uintptr_t(p) - uintptr_t(info.BaseAddress));
}

void installControl(HMODULE provider, const fs::path &scratch, bool midpoint) {
    const auto base = reinterpret_cast<const unsigned char *>(provider);
    const auto dos = reinterpret_cast<const IMAGE_DOS_HEADER *>(base);
    const auto nt = reinterpret_cast<const IMAGE_NT_HEADERS64 *>(base + dos->e_lfanew);
    const auto sections = IMAGE_FIRST_SECTION(nt);
    Program **table = nullptr;
    auto named = [](Program *program, const char *name) {
        return readable(program, sizeof(Program)) && readable(program->name, 64) &&
               std::strncmp(program->name, name, std::strlen(name) + 1) == 0;
    };
    constexpr size_t count = 25;
    for (unsigned s = 0; s < nt->FileHeader.NumberOfSections; ++s) {
        const auto &section = sections[s];
        if (!(section.Characteristics & IMAGE_SCN_MEM_READ) ||
            (section.Characteristics & (IMAGE_SCN_MEM_EXECUTE | IMAGE_SCN_MEM_WRITE)))
            continue;
        for (size_t i = 0; i + count * sizeof(Program *) <= section.Misc.VirtualSize;
             i += sizeof(Program *)) {
            auto slot = reinterpret_cast<Program **>(uintptr_t(base) + section.VirtualAddress + i);
            if (!named(slot[0], "BlendCandidatesFused") || !named(slot[1], "Copy4Channel") ||
                !named(slot[9], "EstimateIntermMvecsScatter") || !named(slot[24], "ZeroBuffer"))
                continue;
            require(!table, "ambiguous 25-program registration");
            table = slot;
        }
    }
    require(table != nullptr, "25-program registration missing");
    // The feature owns these borrowed pointers until process exit.
    static std::array<Program, count> descriptors;
    static std::array<std::vector<char>, count> payloads;
    for (size_t i = 0; i < count; ++i) {
        if (midpoint && i != 9)
            continue;
        require(readable(table[i], sizeof(Program)) && readable(table[i]->name, 96), "program descriptor");
        std::string name(table[i]->name, strnlen_s(table[i]->name, 96));
        require(name.size() < 96 && name.find_first_not_of(
                                        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_") ==
                                        std::string::npos,
                "kernel name");
        std::ifstream input(scratch / (name + (midpoint ? ".midpoint" : ".reference")), std::ios::binary);
        require(input.good(), "extracted control unavailable");
        payloads[i].assign(std::istreambuf_iterator<char>(input), {});
        require(payloads[i].size() >= 16 && payloads[i].size() <= UINT32_MAX, "control payload size");
        descriptors[i] = *table[i];
        descriptors[i].data = payloads[i].data();
        descriptors[i].size = static_cast<uint32_t>(payloads[i].size());
        DWORD old{}, unused{};
        require(VirtualProtect(table + i, sizeof(Program *), PAGE_WRITECOPY, &old) != 0, "open data slot");
        table[i] = &descriptors[i];
        require(VirtualProtect(table + i, sizeof(Program *), old, &unused) != 0, "restore data slot");
    }
}

constexpr char project[] = "e219fb8b-1f40-43bc-94ef-de584fdd9dd7";
std::atomic_bool ready{false};
rsf_streamline_host *adopt(Device &d, const fs::path &scratch, HMODULE runtime) {
    auto start = reinterpret_cast<decltype(&rsf_streamline_host_adopt)>(
        GetProcAddress(runtime, "rsf_streamline_host_adopt"));
    auto load = reinterpret_cast<decltype(&rsf_streamline_host_generation_load)>(
        GetProcAddress(runtime, "rsf_streamline_host_generation_load"));
    require(start && load, "RSF host exports");
    auto directory = scratch.u8string();
    rsf_streamline_host_setup setup{};
    setup.struct_size = sizeof(setup);
    setup.abi_version = RSF_STREAMLINE_HOST_ABI_VERSION;
    setup.runtime_directory_utf8 = directory.c_str();
    setup.dxgi_adapter = d.adapter.Get();
    setup.engine_type = 2;
    setup.engine_version_utf8 = "6000.3";
    setup.project_id_utf8 = project;
    setup.require_signature = 1;
    setup.log = [](void *, const char *msg) {
        std::puts(msg);
        if (std::strstr(msg, "MFG unlock ready:") && std::strstr(msg, "temporal=1 gate=1"))
            ready = true;
    };
    rsf_streamline_host *host = nullptr;
    require(start(&setup, d.device.Get(), d.queue.Get(), &host) == 0 && load(host, 1) == 0 && ready,
            "production MFG initialization");
    return host;
}

void scene(unsigned frame, bool arch, bool ui, Texture &color, Texture &hudless, Texture &motion,
           Texture &depth) {
    const int step = arch ? -9 : 12;
    for (unsigned y = 0; y < height; ++y) {
        const int left = (arch ? 480 + int(60 * std::sin(y * .012)) : 300) + int(frame) * step;
        for (unsigned x = 0; x < width; ++x) {
            unsigned i = y * width + x;
            bool foreground = int(x) >= left && int(x) < left + (arch ? 3 : 5) && y > 50 && y < height - 50;
            unsigned rgb =
                ((x * 7 + y * 13) % 113) << 16 | ((x * 3 + y * 19) % 101) << 8 | ((x * 17 + y * 3) % 97);
            if (arch)
                rgb = int(y) < 360 + int(35 * std::sin(x * .065))
                          ? 0xaf532b
                          : ((x * 7 + y * 13) % 61) << 16 | (58 + (x * 3 + y * 19) % 131) << 8 |
                                ((x * 17 + y * 3) % 99);
            auto pixel = foreground ? 0xff1010ff : 0xff000000 | rgb;
            static_cast<unsigned *>(hudless.map)[i] = pixel;
            static_cast<unsigned *>(color.map)[i] =
                ui && y >= 110 && y < 118 && x >= 345 && x < 420 ? 0xff00dd00 : pixel;
            static_cast<float *>(depth.map)[i] = foreground ? .8f : .2f;
            static_cast<float *>(motion.map)[2 * i] = foreground ? -float(step) : 0;
            static_cast<float *>(motion.map)[2 * i + 1] = 0;
        }
    }
}
NVSDK_NGX_DLSSG_Opt_Eval_Params camera(unsigned frame, unsigned count, unsigned index) {
    NVSDK_NGX_DLSSG_Opt_Eval_Params opt{};
    opt.multiFrameCount = count;
    opt.multiFrameIndex = index;
    opt.cameraMotionIncluded = true;
    opt.depthInverted = true;
    opt.cameraNear = .1f;
    opt.cameraFar = 1000.f;
    opt.cameraFOV = 1;
    opt.cameraAspectRatio = float(width) / height;
    float y = 1.f / std::tan(.5f), x = y / opt.cameraAspectRatio,
          z = opt.cameraNear / (opt.cameraNear - opt.cameraFar);
    float w = opt.cameraFar * opt.cameraNear / (opt.cameraFar - opt.cameraNear);
    opt.cameraViewToClip[0][0] = x;
    opt.cameraViewToClip[1][1] = y;
    opt.cameraViewToClip[2][2] = z;
    opt.cameraViewToClip[2][3] = 1;
    opt.cameraViewToClip[3][2] = w;
    opt.clipToCameraView[0][0] = 1 / x;
    opt.clipToCameraView[1][1] = 1 / y;
    opt.clipToCameraView[2][3] = 1 / w;
    opt.clipToCameraView[3][2] = 1;
    opt.clipToCameraView[3][3] = -z / w;
    for (int j = 0; j < 4; ++j)
        opt.clipToLensClip[j][j] = opt.clipToPrevClip[j][j] = opt.prevClipToClip[j][j] = 1;
    opt.cameraUp[1] = opt.cameraRight[0] = opt.cameraFwd[2] = 1;
    opt.mvecScale[0] = 1.f / width;
    opt.mvecScale[1] = 1.f / height;
    opt.reset = frame == 0;
    opt.motionVectorsInvalidValue = std::numeric_limits<float>::max();
    opt.backbufferSubrectSize = opt.outputInterpSubrectSize = opt.mvecsSubrectSize = opt.depthSubrectSize =
        opt.hudLessSubrectSize = {width, height};
    return opt;
}

int main(int argc, char **argv) try {
    require(argc == 4, "Usage: dlssg-phase-probe stock2|rsf2|rsf3|midpoint3|reference3 pole|arch scene|hud");
    const std::string mode = argv[1], pattern = argv[2], layout = argv[3];
    require(mode == "stock2" || mode == "rsf2" || mode == "rsf3" || mode == "midpoint3" ||
                mode == "reference3",
            "unknown mode");
    require((pattern == "pole" || pattern == "arch") && (layout == "scene" || layout == "hud"),
            "unknown scene or layout");
    const auto scratch = fs::current_path();
    const auto prefix = mode + "-" + pattern + "-" + layout + "-";
    Device d;
    HMODULE runtime = nullptr;
    rsf_streamline_host *host = nullptr;
    if (mode != "stock2") {
        runtime = LoadLibraryW((scratch / "ReScaleFrame.Runtime.dll").c_str());
        require(runtime != nullptr, "load staged Runtime");
        host = adopt(d, scratch, runtime);
    }
    if (mode == "midpoint3" || mode == "reference3") {
        auto provider = GetModuleHandleW(L"nvngx_dlssg.dll");
        wchar_t path[32768]{};
        require(provider && GetModuleFileNameW(provider, path, 32768) &&
                    fs::equivalent(path, scratch / "nvngx_dlssg.dll"),
                "staged provider identity");
        installControl(provider, scratch, mode == "midpoint3");
    }
    const wchar_t *directory = scratch.c_str();
    NVSDK_NGX_FeatureCommonInfo common{};
    common.PathListInfo = {&directory, 1};
    ngx(NVSDK_NGX_D3D12_Init_with_ProjectID(project, NVSDK_NGX_ENGINE_TYPE_CUSTOM, "1.0", directory,
                                            d.device.Get(), &common),
        "NGX init");
    NVSDK_NGX_Parameter *parameters = nullptr;
    ngx(NVSDK_NGX_D3D12_GetCapabilityParameters(&parameters), "NGX parameters");
    NVSDK_NGX_DLSSG_Create_Params create{width, height, DXGI_FORMAT_R8G8B8A8_UNORM, width, height, false};
    NVSDK_NGX_Handle *feature = nullptr;
    ngx(NGX_D3D12_CREATE_DLSSG(d.list.Get(), 1, 1, &feature, parameters, &create), "create DLSS-G");
    d.submit();
    Texture color(d, DXGI_FORMAT_R8G8B8A8_UNORM, 4), hudless(d, DXGI_FORMAT_R8G8B8A8_UNORM, 4);
    Texture depth(d, DXGI_FORMAT_R32_FLOAT, 4), motion(d, DXGI_FORMAT_R32G32_FLOAT, 8),
        output(d, DXGI_FORMAT_R8G8B8A8_UNORM, 4, true);
    const unsigned count = mode.back() == '3' ? 2 : 1;
    for (unsigned frame = 0; frame < 9; ++frame) {
        scene(frame, pattern == "arch", layout == "hud", color, hudless, motion, depth);
        for (auto *texture : {&color, &hudless, &motion, &depth})
            texture->copy(d);
        d.submit();
        for (unsigned index = 1; index <= count; ++index) {
            auto opt = camera(frame, count, index);
            NVSDK_NGX_D3D12_DLSSG_Eval_Params inputs{};
            inputs.pBackbuffer = color.texture.Get();
            inputs.pDepth = depth.texture.Get();
            inputs.pMVecs = motion.texture.Get();
            inputs.pHudless = layout == "hud" ? hudless.texture.Get() : nullptr;
            inputs.pOutputInterpFrame = output.texture.Get();
            ngx(NGX_D3D12_EVALUATE_DLSSG(d.list.Get(), feature, parameters, &inputs, &opt),
                "evaluate DLSS-G");
            output.copy(d);
            d.submit();
            if (frame >= 6) {
                std::ofstream image(
                    scratch / (prefix + std::to_string(frame) + "-" + std::to_string(index) + ".rgba"),
                    std::ios::binary);
                image.write(static_cast<char *>(output.map), width * height * 4);
                require(image.good(), "save readback");
            }
        }
    }
    ngx(NVSDK_NGX_D3D12_ReleaseFeature(feature), "release DLSS-G");
    ngx(NVSDK_NGX_D3D12_DestroyParameters(parameters), "release parameters");
    // The process owns the shared NGX initialization. Release RSF's host before its device.
    if (host) {
        auto destroy = reinterpret_cast<decltype(&rsf_streamline_host_destroy)>(
            GetProcAddress(runtime, "rsf_streamline_host_destroy"));
        require(destroy != nullptr, "RSF destroy export");
        destroy(host);
    } else
        ngx(NVSDK_NGX_D3D12_Shutdown1(d.device.Get()), "NGX shutdown");
    std::printf("%s: saved frames 6-8, %u intermediate(s) per source\n", prefix.c_str(), count);
    return 0;
} catch (const std::exception &e) {
    std::fprintf(stderr, "%s\n", e.what());
    return 1;
}
