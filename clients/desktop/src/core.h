#pragma once

#include <cstddef>
#include <cstdint>

extern "C" {
int32_t zdesk_identity(const char *path, uint8_t *out, size_t capacity);
int64_t zdesk_open(const char *path, const char *address, const char *pin, uint8_t *out, size_t capacity);
int64_t zdesk_open_workspace(const char *path, const char *address, const char *pin, uint8_t *out, size_t capacity);
int32_t zdesk_workspace_request(int64_t handle, const char *request);
int32_t zdesk_workspace_request_for_generation(int64_t handle, uint32_t generation, const char *request);
int32_t zdesk_workspace_reply(int64_t handle, uint8_t *out, size_t capacity);
int32_t zdesk_details(int64_t handle, uint8_t *out, size_t capacity);
int64_t zdesk_frame(int64_t handle, uint8_t *out, size_t capacity, uint32_t wait_ms);
int64_t zdesk_timed_frame(int64_t handle, uint8_t *out, size_t capacity, uint32_t wait_ms);
int32_t zdesk_audio(int64_t handle, uint8_t *out, size_t capacity, uint32_t wait_ms);
// Positive values pack the RTP-relative time in microseconds above the low 11 length bits.
int64_t zdesk_timed_audio(int64_t handle, uint8_t *out, size_t capacity, uint32_t wait_ms);
int64_t zdesk_synchronized_audio(int64_t handle, uint8_t *out, size_t capacity, uint32_t wait_ms);
uint32_t zdesk_playout_delay(int64_t handle, uint64_t capture_us);
int32_t zdesk_input(int64_t handle, int32_t kind, int32_t a, int32_t b);
void zdesk_close(int64_t handle);
}

constexpr uint64_t zdeskCaptureTime = 1ULL << 61;
