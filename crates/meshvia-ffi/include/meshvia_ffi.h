/*
 * MeshVia P0 C ABI (version 1)
 *
 * Ownership and threading contract:
 *  - meshvia_engine_new() copies the JSON config; the caller retains ownership
 *    of the input buffer. The returned handle is owned by the caller and must be
 *    released exactly once with meshvia_engine_free().
 *  - All output is written into caller-provided buffers. Rust never returns a
 *    pointer that the caller must free.
 *  - A handle must not be freed while another thread is using it. Lifecycle
 *    calls are internally serialized; packet pump calls may run on separate
 *    threads but must stop before free.
 *  - Any panic inside Rust is caught at this boundary and reported as
 *    MESHVIA_FFI_ERR_INTERNAL (or a null handle plus JSON error).
 *  - JSON buffers should be at least MESHVIA_FFI_MAX_JSON_BYTES. If a buffer is
 *    too small, the call returns MESHVIA_FFI_ERR_BUFFER and writes nothing.
 *  - Errors with a MeshError code are reported as JSON through
 *    meshvia_engine_last_error() for lifecycle calls. Packet/JSON functions use
 *    the return code; the detailed error is not a control-flow input.
 *
 * This ABI only controls a local tunnel. It exposes no file, shell, remote
 * desktop or Publish operation.
 */

#ifndef MESHVIA_FFI_H
#define MESHVIA_FFI_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define MESHVIA_FFI_ABI_VERSION 1u
#define MESHVIA_FFI_MAX_JSON_BYTES (16u * 1024u)
#define MESHVIA_FFI_MAX_PACKET_BYTES 65535u
#define MESHVIA_FFI_MAX_CONFIG_BYTES (64u * 1024u)

/* Return codes. */
#define MESHVIA_FFI_OK 0
#define MESHVIA_FFI_ERR_NULL (-1)
#define MESHVIA_FFI_ERR_BUFFER (-2)
#define MESHVIA_FFI_ERR_STATE (-3)
#define MESHVIA_FFI_ERR_BACKPRESSURE (-4)
#define MESHVIA_FFI_ERR_CLOSED (-5)
#define MESHVIA_FFI_ERR_INTERNAL (-6)
#define MESHVIA_FFI_ERR_INVALID (-7)

/* Network change codes accepted by meshvia_engine_push_network_change(). */
#define MESHVIA_NETWORK_INTERFACE_ADDED 0u
#define MESHVIA_NETWORK_INTERFACE_REMOVED 1u
#define MESHVIA_NETWORK_INTERFACE_CHANGED 2u
#define MESHVIA_NETWORK_PATH_SATISFIED 3u
#define MESHVIA_NETWORK_PATH_UNSATISFIED 4u
#define MESHVIA_NETWORK_WAKE 5u
#define MESHVIA_NETWORK_SLEEP 6u
#define MESHVIA_NETWORK_UNKNOWN 7u

typedef void *MeshviaEngine;

uint32_t meshvia_ffi_abi_version(void);

/* Writes a JSON EngineInfo document. */
int32_t meshvia_engine_info(uint8_t *buffer, size_t capacity);

/*
 * Creates an engine from a UTF-8 JSON EngineConfig.
 * On failure returns NULL and, when error_buffer is valid, writes a MeshError
 * JSON document. device_id may be null during P0 (identity is P1 work).
 */
MeshviaEngine meshvia_engine_new(const uint8_t *config,
                                 size_t config_len,
                                 uint8_t *error_buffer,
                                 size_t error_capacity);

/* Stops (best effort) and releases the engine. Accepts NULL. */
void meshvia_engine_free(MeshviaEngine engine);

int32_t meshvia_engine_start(MeshviaEngine engine);
int32_t meshvia_engine_stop(MeshviaEngine engine);

/* Copies one complete IP packet into the tunnel's inbound queue. */
int32_t meshvia_engine_push_inbound(MeshviaEngine engine,
                                    const uint8_t *data,
                                    size_t len);

/*
 * Copies the oldest outbound packet into buffer.
 * Returns the packet length, 0 when the queue is empty, or
 * MESHVIA_FFI_ERR_BUFFER when capacity is smaller than the packet.
 */
int32_t meshvia_engine_drain_outbound(MeshviaEngine engine,
                                      uint8_t *buffer,
                                      size_t capacity);

/* Returns one JSON RuntimeEvent, or 0 when no event is queued. */
int32_t meshvia_engine_next_event(MeshviaEngine engine,
                                  uint8_t *buffer,
                                  size_t capacity);

/* Returns a JSON RuntimeSnapshot. */
int32_t meshvia_engine_snapshot(MeshviaEngine engine,
                                uint8_t *buffer,
                                size_t capacity);

/*
 * Runs an ICMP echo round trip through the tunnel. family is 4 or 6;
 * timeout_ms is 100..=60000. Returns a JSON SelfTestReport (passed=false on
 * timeout) or a negative return code when the engine is not running.
 * The host packet pump must keep draining outbound and pushing inbound while
 * this call is in progress.
 */
int32_t meshvia_engine_selftest(MeshviaEngine engine,
                                uint32_t family,
                                uint32_t timeout_ms,
                                uint8_t *buffer,
                                size_t capacity);

int32_t meshvia_engine_push_network_change(MeshviaEngine engine,
                                           uint32_t kind,
                                           uint32_t interface_count);

/* Returns the last lifecycle/API error as JSON, or 0 when none. */
int32_t meshvia_engine_last_error(MeshviaEngine engine,
                                  uint8_t *buffer,
                                  size_t capacity);

#ifdef __cplusplus
}
#endif

#endif /* MESHVIA_FFI_H */
