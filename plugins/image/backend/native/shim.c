/*
 * The engine's C layer for Rust (`ccsd_*`): a flat pass-through over stable-diffusion.cpp's public
 * header (`include/stable-diffusion.h` at the commit in ../vendor/REVISION, read from that file),
 * plus ggml's device list for the machine's graphics memory. Every value crossing it is a pointer,
 * an integer, a float or a C string, so no struct layout of the library is copied into Rust except
 * `sd_generation_progress_t`, which the progress callback hands over (mirrored in
 * src/engine/sdcpp.rs).
 *
 * Only these functions are exported from the shared library (the rest is hidden or internal);
 * referencing each library function here is also what pulls its code out of the static archives.
 */

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#include "ggml-backend.h"
#include "stable-diffusion.h"

#define CCSD_API __attribute__((visibility("default")))

#ifndef CCSD_BACKEND_NAME
#define CCSD_BACKEND_NAME "unknown"
#endif

/* ---- build and errors ---- */

CCSD_API const char* ccsd_backend(void) { return CCSD_BACKEND_NAME; }
CCSD_API const char* ccsd_version(void) { return sd_version(); }
CCSD_API const char* ccsd_commit(void) { return sd_commit(); }
CCSD_API const char* ccsd_system_info(void) { return sd_get_system_info(); }
CCSD_API const char* ccsd_last_error(void) { return sd_get_last_error(); }
CCSD_API int32_t ccsd_physical_cores(void) { return sd_get_num_physical_cores(); }

/* ---- the machine's graphics device ----
 * The device with the most memory among the GPUs ggml registered (a discrete card before an
 * integrated one of the same size). Returns 0 when there is none, 1 for a discrete GPU, 2 for an
 * integrated one (Apple's Metal device counts as integrated: its memory is the machine's). `name`
 * gets the device's description, cut to `name_len - 1` bytes. */
CCSD_API int ccsd_gpu(char* name, size_t name_len, uint64_t* free_bytes, uint64_t* total_bytes) {
    int best_kind = 0;
    size_t best_total = 0;
    size_t best_free = 0;
    const char* best_name = "";
    size_t count = ggml_backend_dev_count();
    for (size_t i = 0; i < count; ++i) {
        ggml_backend_dev_t device = ggml_backend_dev_get(i);
        enum ggml_backend_dev_type type = ggml_backend_dev_type(device);
        int kind = type == GGML_BACKEND_DEVICE_TYPE_GPU ? 1 : type == GGML_BACKEND_DEVICE_TYPE_IGPU ? 2 : 0;
        if (kind == 0) {
            continue;
        }
        size_t free_now = 0;
        size_t total = 0;
        ggml_backend_dev_memory(device, &free_now, &total);
        if (best_kind == 0 || total > best_total || (total == best_total && kind == 1 && best_kind == 2)) {
            best_kind = kind;
            best_total = total;
            best_free = free_now;
            const char* description = ggml_backend_dev_description(device);
            best_name = description ? description : ggml_backend_dev_name(device);
        }
    }
    if (free_bytes) *free_bytes = (uint64_t) best_free;
    if (total_bytes) *total_bytes = (uint64_t) best_total;
    if (name && name_len > 0) {
        size_t n = strlen(best_name);
        if (n >= name_len) n = name_len - 1;
        memcpy(name, best_name, n);
        name[n] = '\0';
    }
    return best_kind;
}

/* ---- options ---- */

/* `purpose`: 0 context, 1 image generation, 2 upscaler, 3 upscale. */
CCSD_API sd_opt_t* ccsd_opt_create(int purpose) {
    switch (purpose) {
        case 0: return sd_ctx_opt_create();
        case 1: return sd_img_gen_opt_create();
        case 2: return sd_upscaler_opt_create();
        case 3: return sd_upscale_opt_create();
        default: return NULL;
    }
}
CCSD_API void ccsd_opt_free(sd_opt_t* opt) { sd_opt_free(opt); }
CCSD_API int ccsd_opt_set_bool(sd_opt_t* opt, const char* key, bool value) { return (int) sd_opt_set_bool(opt, key, value); }
CCSD_API int ccsd_opt_set_int(sd_opt_t* opt, const char* key, int64_t value) { return (int) sd_opt_set_int(opt, key, value); }
CCSD_API int ccsd_opt_set_float(sd_opt_t* opt, const char* key, double value) { return (int) sd_opt_set_float(opt, key, value); }
CCSD_API int ccsd_opt_set_string(sd_opt_t* opt, const char* key, const char* value) { return (int) sd_opt_set_string(opt, key, value); }
CCSD_API int ccsd_opt_set_tensor(sd_opt_t* opt, const char* key, const sd_tensor_t* tensor) { return (int) sd_opt_set_tensor(opt, key, tensor); }
CCSD_API int ccsd_opt_set_tensors(sd_opt_t* opt, const char* key, const sd_tensor_t* const* tensors, size_t count) {
    return (int) sd_opt_set_tensors(opt, key, tensors, count);
}

/* ---- tensors (pictures: U8 [channels, width, height], channels interleaved) ---- */

CCSD_API sd_tensor_t* ccsd_image_create(int64_t channels, int64_t width, int64_t height, const uint8_t* data, size_t size) {
    int64_t shape[3] = {channels, width, height};
    return sd_tensor_create(SD_TENSOR_U8, 3, shape, data, size);
}
CCSD_API void ccsd_tensor_free(sd_tensor_t* tensor) { sd_tensor_free(tensor); }
CCSD_API int32_t ccsd_tensor_type(const sd_tensor_t* tensor) { return sd_tensor_type(tensor); }
CCSD_API size_t ccsd_tensor_rank(const sd_tensor_t* tensor) { return sd_tensor_rank(tensor); }
CCSD_API int64_t ccsd_tensor_dim(const sd_tensor_t* tensor, size_t axis) { return sd_tensor_dim(tensor, axis); }
CCSD_API size_t ccsd_tensor_bytes(const sd_tensor_t* tensor) { return sd_tensor_byte_size(tensor); }
CCSD_API const void* ccsd_tensor_data(const sd_tensor_t* tensor) { return sd_tensor_data(tensor); }

/* ---- context and generation ---- */

CCSD_API int ccsd_ctx_create(const sd_opt_t* opt, sd_ctx_t** out) { return (int) sd_ctx_create(opt, out); }
CCSD_API void ccsd_ctx_free(sd_ctx_t* ctx) { sd_ctx_free(ctx); }
CCSD_API int ccsd_generate_image(sd_ctx_t* ctx, const sd_opt_t* opt, sd_result_t** out) { return (int) sd_generate_image(ctx, opt, out); }
CCSD_API bool ccsd_supports_image(const sd_ctx_t* ctx) { return sd_ctx_supports_image_generation(ctx); }
/* `mode`: 0 stop now (SD_CANCEL_ALL), 1 finish the current picture (SD_CANCEL_NEW_LATENTS),
 * 2 clear a pending stop (SD_CANCEL_RESET). */
CCSD_API void ccsd_cancel(sd_ctx_t* ctx, int mode) {
    enum sd_cancel_mode_t value = mode == 1 ? SD_CANCEL_NEW_LATENTS : mode == 2 ? SD_CANCEL_RESET : SD_CANCEL_ALL;
    sd_cancel_generation(ctx, value);
}
/* Release the model components the context keeps loaded; they load again on the next picture. */
CCSD_API int ccsd_unload(sd_ctx_t* ctx) {
    sd_dgl_ctx_t* dgl = sd_ctx_get_dgl_ctx(ctx);
    if (!dgl) return (int) SD_STATUS_INVALID_ARGUMENT;
    return (int) sd_dgl_ctx_unload_models(dgl);
}

/* ---- results ---- */

CCSD_API size_t ccsd_result_count(const sd_result_t* result) { return sd_result_get_image_count(result); }
CCSD_API const sd_tensor_t* ccsd_result_image(const sd_result_t* result, size_t index) { return sd_result_get_image(result, index); }
CCSD_API void ccsd_result_free(sd_result_t* result) { sd_result_free(result); }

/* ---- callbacks ---- */

CCSD_API void ccsd_set_log(sd_log_cb_t cb, void* data) { sd_set_log_callback(cb, data); }
CCSD_API void ccsd_set_progress(sd_progress_cb_t cb, void* data) { sd_set_progress_callback(cb, data); }
CCSD_API void ccsd_set_generation_progress(sd_ctx_t* ctx, sd_generation_progress_cb_t cb, void* data) {
    sd_set_generation_progress_callback(ctx, cb, data);
}
CCSD_API int ccsd_set_preview(sd_preview_cb_t cb, const char* mode, int interval, bool denoised, bool noisy, void* data) {
    return (int) sd_set_preview_callback(cb, mode, interval, denoised, noisy, data);
}

/* ---- upscaling ---- */

CCSD_API int ccsd_upscaler_create(const sd_opt_t* opt, sd_upscaler_t** out) { return (int) sd_upscaler_create(opt, out); }
CCSD_API void ccsd_upscaler_free(sd_upscaler_t* upscaler) { sd_upscaler_free(upscaler); }
CCSD_API int ccsd_upscale(sd_upscaler_t* upscaler, const sd_opt_t* opt, sd_result_t** out) { return (int) sd_upscale(upscaler, opt, out); }
CCSD_API int ccsd_upscaler_scale(const sd_upscaler_t* upscaler) { return sd_upscaler_get_scale(upscaler); }
