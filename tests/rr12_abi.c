// SPDX-License-Identifier: MIT
// The ray reconstruction interface from C: layouts, and refusals that touch no device.
#include <rescaleframe/native_sr_d3d12.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>

#define CHECK(condition) do { if (!(condition)) { printf("RR12 ABI failed at line %d\n", __LINE__); return 1; } } while (0)
#define REFUSED RSF_BACKEND_ERROR_INVALID_ARGUMENT

_Static_assert(sizeof(rsf_rr12_setup) == 88 && offsetof(rsf_rr12_setup, log) == 72, "RR12 setup layout");
_Static_assert(sizeof(rsf_rr12_options) == 40, "RR12 options layout");
_Static_assert(sizeof(rsf_rr12_request) == 32, "RR12 request layout");
_Static_assert(sizeof(rsf_rr12_decision) == 48, "RR12 decision layout");
_Static_assert(sizeof(rsf_rr12_provider) == 40, "RR12 provider layout");
_Static_assert(sizeof(rsf_rr12_frame) == 160 && offsetof(rsf_rr12_frame, diffuse) == 88, "RR12 frame layout");
// What an integration built before the interface hands in stays a whole structure.
_Static_assert(offsetof(rsf_sr12_inputs, ray_reconstruction) == 40 && sizeof(rsf_sr12_inputs) == 56,
    "SR12 inputs layout");

int main(void)
{
    int placeholder = 0;
    rsf_rr12* context = (rsf_rr12*)&placeholder;
    rsf_rr12_setup setup = {0};
    setup.struct_size = sizeof(setup);
    setup.abi_version = RSF_RR12_ABI_VERSION;
    setup.device = &placeholder;
    setup.max_render_width = 1280;
    setup.max_render_height = 720;

    CHECK(rsf_rr12_create(&setup, NULL) == REFUSED);
    CHECK(rsf_rr12_create(NULL, &context) == REFUSED && !context);
    rsf_rr12_setup changed = setup; changed.struct_size = sizeof(setup) - 1;
    CHECK(rsf_rr12_create(&changed, &context) == REFUSED);
    changed = setup; changed.abi_version = RSF_RR12_ABI_VERSION + 1;
    CHECK(rsf_rr12_create(&changed, &context) == RSF_BACKEND_ERROR_ABI_MISMATCH);
    changed = setup; changed.max_render_height = 0;
    CHECK(rsf_rr12_create(&changed, &context) == REFUSED);
    changed = setup; changed.device = NULL;
    CHECK(rsf_rr12_create(&changed, &context) == REFUSED);
    changed = setup; changed.configuration_path = L"C:\\settings.ini";
    CHECK(rsf_rr12_create(&changed, &context) == REFUSED);
    rsf_rr12_options options = {0};
    options.struct_size = sizeof(options);
    options.choice = RSF_RR_CHOICES;
    changed = setup; changed.defaults = &options;
    CHECK(rsf_rr12_create(&changed, &context) == REFUSED && !context);

    rsf_rr12_request request = {0};
    request.struct_size = sizeof(request);
    rsf_rr12_decision decision = {0};
    decision.struct_size = sizeof(decision);
    rsf_rr12_frame frame = {0};
    frame.struct_size = sizeof(frame);
    rsf_rr12_provider provider = {0};
    provider.struct_size = sizeof(provider);
    CHECK(rsf_rr12_begin_frame(NULL, &request, &decision) == REFUSED);
    CHECK(rsf_rr12_denoise(NULL, &placeholder, &frame, 0) == REFUSED);
    CHECK(rsf_rr12_get_options(NULL, &options) == REFUSED);
    CHECK(rsf_rr12_set_options(NULL, &options) == REFUSED);
    CHECK(rsf_rr12_get_provider(NULL, RSF_RR_DLSS, &provider) == REFUSED);
    rsf_rr12_destroy(NULL);
    printf("RR12 ABI passed\n");
    return 0;
}
