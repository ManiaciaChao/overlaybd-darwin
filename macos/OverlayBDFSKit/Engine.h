#pragma once
#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>
// Returns errno (zero on success). Buffers remain owned by FSKit.
int obd_open(const char *directory, bool writable, uint64_t *handle, uint64_t *capacity);
int obd_read(uint64_t handle, uint64_t offset, void *buffer, size_t length, size_t *actual);
int obd_write(uint64_t handle, uint64_t offset, const void *buffer, size_t length, size_t *actual);
// Ordered block backend only. Units are logical sectors, not file offsets.
// Serialize conflicting I/O through completion. Never infer free sectors.
int obd_unmap_blocks(uint64_t handle, uint64_t first, uint64_t count);
// Explicit packed/VDO range discard; FSKit does not forward guest TRIM.
int obd_discard_vdo(uint64_t handle, uint64_t offset, size_t length);
int obd_flush(uint64_t handle);
int obd_close(uint64_t handle);
