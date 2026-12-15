#pragma once
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#ifdef _WIN32
#define OS_EXPORT __declspec(dllexport)
#else
#define OS_EXPORT
#endif

typedef struct {
    float in_peak;
    float out_l_peak;
    float out_r_peak;
    float real_cpu_pct;
    float est_pedal_pct;
    int   dsp_paused;
    uint64_t blocks;
} os_meter_snapshot;

/* Virtual 16 MB NOR flash access (call before os_start to populate demo-flash or persisted flash.bin). */
OS_EXPORT uint8_t *os_flash_ptr(void);
OS_EXPORT uint32_t os_flash_size(void);
OS_EXPORT uint32_t os_flash_beat(void);

/* Hardware wiring setup (call before os_start for Tiny Stomp encoder pins). */
OS_EXPORT void os_set_enc(int port, int a, int b);

/* Lifecycle: os_start launches the firmware main() thread; os_stop joins it cleanly for DLL unload. */
OS_EXPORT int  os_start(void);
OS_EXPORT void os_stop(void);

/* Real-time audio callback (48 kHz mono in -> stereo out; handles any frame count via 32-frame blocks). */
OS_EXPORT void os_process_block(const float *in_mono, float *out_l, float *out_r, int frames);

/* Controls (thread-safe, may be called from UI thread at any time). */
OS_EXPORT void os_pin(int port, int bit, int low);
OS_EXPORT void os_turn(int steps);
OS_EXPORT void os_adc(int ch, int val);
OS_EXPORT void os_set_dsp_mode(int uncapped_desktop);

/* Screen framebuffer (320 x 240). */
OS_EXPORT const uint16_t *os_fb(void);
OS_EXPORT uint32_t os_fb_gen(void);
OS_EXPORT void os_copy_fb_rgba(uint8_t *dst_rgba);

/* LEDs (PWM duty in per-mille 0..1000). */
OS_EXPORT int  os_lit(int port, int bit);
OS_EXPORT void os_lit_reset(void);
OS_EXPORT int  os_lit_ticks(void);

/* USB command console bridge. */
OS_EXPORT void os_send(const char *line);
OS_EXPORT int  os_read_out(char *dst, int cap);

/* Meters & status. */
OS_EXPORT void os_get_meters(os_meter_snapshot *out);

/* Synchronous NAM / IR slot import and listing (kind: 1 = NAM, 2 = IR; slot_idx: 0..99). */
OS_EXPORT int os_import_slot(int kind, int slot_idx, const uint8_t *image, uint32_t len, int select_after, char *err_buf, int err_cap);
OS_EXPORT int os_delete_slot(int kind, int slot_idx, char *err_buf, int err_cap);
OS_EXPORT int os_slot_name(int kind, int slot_idx, char *name_buf, int cap);

#ifdef __cplusplus
}
#endif
