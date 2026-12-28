// SPDX-License-Identifier: MIT
// Ray reconstruction on Vulkan and the sized upscaler setup from C: layouts, and refusals that touch
// no device.
#include <rescaleframe/native_sr_split_vulkan.h>
#include <rescaleframe/ray_reconstruction_d3d12.h>
#include <rescaleframe/ray_reconstruction_vulkan.h>
#include <stddef.h>
#include <stdio.h>

#define CHECK(condition) do { if (!(condition)) { printf("RRVK ABI failed at line %d\n", __LINE__); return 1; } } while (0)
#define REFUSED RSF_BACKEND_ERROR_INVALID_ARGUMENT

_Static_assert(sizeof(rsf_rrvk_runtime) == 40, "runtime layout");
_Static_assert(sizeof(rsf_rrvk_requirements) == 32 && offsetof(rsf_rrvk_requirements, extensions) == 24,
    "requirements layout");
_Static_assert(sizeof(rsf_rrvk_setup) == 128 && offsetof(rsf_rrvk_setup, timeline) == 72, "setup layout");
_Static_assert(sizeof(rsf_rrvk_image) == 40 && offsetof(rsf_rrvk_image, layout) == 28, "image layout");
_Static_assert(sizeof(rsf_rrvk_frame) == 680 && offsetof(rsf_rrvk_frame, color) == 40
    && offsetof(rsf_rrvk_frame, output) == 560, "frame layout");
// One size for both: the sized setup is a record of its own, and what hosts embed has not grown.
_Static_assert(sizeof(rsf_srvk_engine_inputs) == 64 && offsetof(rsf_srvk_engine_inputs, log) == 48,
    "input extent layout");
_Static_assert(sizeof(rsf_srvk_setup) == 88, "SR setup layout");
_Static_assert(sizeof(rsf_rr12_decision) == sizeof(rsf_rr_decision), "one decision for both");

int main(void)
{
    int placeholder = 0;
    rsf_rrvk* context = (rsf_rrvk*)&placeholder;
    rsf_rrvk_runtime runtime = {0};
    rsf_rrvk_requirements needs = {0};
    rsf_rrvk_setup setup = {0};
    runtime.struct_size = sizeof(runtime);
    runtime.abi_version = RSF_RRVK_ABI_VERSION;
    needs.struct_size = sizeof(needs);
    // Without a project NVIDIA's library cannot be asked.
    CHECK(rsf_rrvk_instance_requirements(&runtime, &needs) == REFUSED);
    CHECK(rsf_rrvk_instance_requirements(&runtime, NULL) == REFUSED);
    CHECK(rsf_rrvk_instance_requirements(NULL, &needs) == REFUSED);
    CHECK(rsf_rrvk_device_requirements(&runtime, NULL, NULL, NULL, &needs) == REFUSED);
    runtime.abi_version = RSF_RRVK_ABI_VERSION + 1;
    CHECK(rsf_rrvk_instance_requirements(&runtime, &needs) == RSF_BACKEND_ERROR_ABI_MISMATCH);

    setup.struct_size = sizeof(setup);
    setup.abi_version = RSF_RRVK_ABI_VERSION;
    CHECK(rsf_rrvk_create(&setup, NULL) == REFUSED);
    CHECK(rsf_rrvk_create(&setup, &context) == REFUSED && !context);
    setup.abi_version = RSF_RRVK_ABI_VERSION + 1;
    CHECK(rsf_rrvk_create(&setup, &context) == RSF_BACKEND_ERROR_ABI_MISMATCH);
    setup.struct_size -= 1;
    CHECK(rsf_rrvk_create(&setup, &context) == REFUSED);

    rsf_srvk_engine_inputs extent = {0};
    extent.struct_size = sizeof(extent);
    extent.abi_version = RSF_SRVK_ENGINE_INPUTS_ABI_VERSION;
    rsf_rr_request request = {0};
    request.struct_size = sizeof(request);
    rsf_rr_decision decision = {0};
    decision.struct_size = sizeof(decision);
    rsf_rr_options options = {0};
    options.struct_size = sizeof(options);
    rsf_rr_provider provider = {0};
    provider.struct_size = sizeof(provider);
    rsf_rrvk_frame frame = {0};
    frame.struct_size = sizeof(frame);
    CHECK(rsf_rrvk_set_size(NULL, RSF_QUALITY_QUALITY, 128, 72, &extent) == REFUSED);
    CHECK(rsf_rrvk_begin_frame(NULL, &request, &decision) == REFUSED);
    CHECK(rsf_rrvk_denoise(NULL, &placeholder, &frame, 1) == REFUSED);
    CHECK(rsf_rrvk_evaluate(NULL, &placeholder, &frame, 1) == REFUSED);
    CHECK(rsf_rrvk_get_options(NULL, &options) == REFUSED);
    CHECK(rsf_rrvk_set_options(NULL, &options) == REFUSED);
    CHECK(rsf_rrvk_get_provider(NULL, RSF_RR_DLSS, &provider) == REFUSED);
    CHECK(rsf_rrvk_destroy(NULL) == RSF_BACKEND_OK);

    rsf_srvk* upscaler = (rsf_srvk*)&placeholder;
    rsf_fsr4vk* split = (rsf_fsr4vk*)&placeholder;
    rsf_srvk_setup plain = {0};
    CHECK(rsf_srvk_create_inputs(&plain, NULL, &upscaler) == REFUSED && !upscaler);
    CHECK(rsf_srvk_create_inputs(&plain, &extent, &upscaler) == REFUSED && !upscaler);
    CHECK(rsf_srvk_fsr4_create_inputs(&plain, &extent, NULL, &split) == REFUSED && !split);
    extent.width = 1920;
    CHECK(rsf_srvk_create_inputs(&plain, &extent, &upscaler) == REFUSED);
    extent.abi_version += 1;
    CHECK(rsf_srvk_create_inputs(&plain, &extent, &upscaler) == RSF_BACKEND_ERROR_ABI_MISMATCH);
    printf("RRVK ABI passed\n");
    return 0;
}
