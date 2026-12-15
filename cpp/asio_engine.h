#pragma once
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef void (*os_audio_cb)(const float *in_mono, float *out_l, float *out_r, int frames, void *user);

typedef struct {
    int    num_inputs;
    int    num_outputs;
    double sample_rate;
    long   min_block;
    long   max_block;
    long   pref_block;
    long   granularity;
    long   active_block;
    long   in_latency;
    long   out_latency;
    int    in_ch;
    int    out_l_ch;
    int    out_r_ch;
    int    streaming;
    uint64_t callbacks;
    uint32_t reset_requests;
    char   driver_name[64];
} os_asio_status;

/* Lists installed ASIO driver names separated by '\n'. Returns count or -1. */
int  os_asio_list_drivers(char *buf, int cap);

/* Opens driver, sets 48 kHz, creates mono-in / stereo-out buffers, and starts ASIO streaming. */
int  os_asio_open(const char *driver_name, void *hwnd, int in_ch, int out_l_ch, int out_r_ch,
                  double sample_rate, long req_block, os_audio_cb cb, void *user,
                  char *err_buf, int err_cap);

/* Stops streaming and releases the ASIO driver cleanly. */
void os_asio_close(void);

/* Pause/swap the audio callback without closing the ASIO driver (used for pedal model switching). */
void os_asio_pause_cb(int pause);
void os_asio_set_cb(os_audio_cb cb, void *user);

/* Lock-free host controls (safe from UI thread at any time). */
void os_asio_set_input_gain(float linear_gain);
void os_asio_set_mute(int mute);
void os_asio_set_dry_bypass(int dry_bypass);

/* Opens the driver's native ASIO Control Panel (e.g. UA Volt buffer settings). */
void os_asio_control_panel(void);

/* Reads active driver status & channel names (valid while driver is open). */
void os_asio_get_status(os_asio_status *out);
int  os_asio_get_channel_name(int is_input, int ch, char *buf, int cap);
uint32_t os_asio_reset_requests(void);

#ifdef __cplusplus
}
#endif
