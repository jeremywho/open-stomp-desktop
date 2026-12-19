/* Wraps upstream firmware/apps/v7-ui/main.c cleanly for openstomp_fw.dll.
 * Renames main -> fw_main so it runs on the firmware worker thread, exposes
 * realistic DSP load estimates, and processes host NAM/IR slot imports on the
 * firmware thread so flash/slot/DSP state never races. */
#include "native_sim.h"
#include <string.h>

#define main fw_main
#include "../third_party/open-stomp-firmware/firmware/apps/v7-ui/main.c"
#undef main

/* Input De-emphasis undoes the pedal's analog +8 dB treble lift; a flat interface input (UA Volt Hi-Z) has none.
 * settings_defaults() snapshots this as the default before settings_load() applies a saved user choice. */
int fw_main_desktop(void)
{
    s_in_flat = 0.0f;
    in_flat = 0.0f;
    in_flat_w = 0.0f;
    return fw_main();
}

int sim_dsp_tenths(void)
{
    if (tun_on) return 150;
    float l = 2.0f;
    for (int k = 0; k < chain_len; k++) {
        int b = chain_list[k];
        float on = b < DSP_BLOCKS ? *base_on[b] : x_on[b - DSP_BLOCKS];
        if (on > 0.5f) l += ovl_cost(b) * 0.85f;
    }
    return (int)(l * 10.0f);
}

uint32_t sim_dsp_period(void)
{
    return dsp_period ? dsp_period : 400000u;
}

uint32_t sim_dsp_cycles(void)
{
    return (uint32_t)((uint64_t)sim_dsp_tenths() * sim_dsp_period() / 1000u);
}

void sim_audio_block(void)
{
    if (!tun_on) ovl_guard(chain_len);
}

/* ---- Thread-safe slot import/delete bridge (executed on firmware main thread via usb_task) ----------------------- */
static volatile int g_req_state = 0; /* 0 = idle, 1 = pending, 2 = done */
static int g_req_op = 0;             /* 1 = import, 2 = delete */
static int g_req_kind = 0;
static int g_req_slot = 0;
static int g_req_select = 0;
static const uint8_t *g_req_data = NULL;
static uint32_t g_req_len = 0;
static int g_req_result = 0;
static char g_req_err[128];

void sim_poll_host_requests(void)
{
    if (__atomic_load_n(&g_req_state, __ATOMIC_ACQUIRE) != 1) return;

    struct picker *pk = g_req_kind == SLOT_KIND_NAM ? &pk_nam : g_req_kind == SLOT_KIND_IR ? &pk_ir : NULL;
    g_req_err[0] = 0;
    if (!pk || g_req_slot < 0 || g_req_slot >= SLOT_COUNT) {
        g_req_result = -1;
        strncpy(g_req_err, "invalid kind or slot index", sizeof(g_req_err) - 1);
    } else if (g_req_op == 1) {
        int e = slot_save(pk->kind, g_req_slot, g_req_data, g_req_len);
        scan_slots(pk);
        pk->slot_gen++;
        if (e == 0 && g_req_select) {
            *pk->sel = (float)(M_SLOT0 + g_req_slot);
        }
        g_req_result = e;
        if (e != 0) {
            strncpy(g_req_err, "slot_save failed (invalid OSSB image or CRC)", sizeof(g_req_err) - 1);
        }
    } else if (g_req_op == 2) {
        int e = slot_delete(pk->kind, g_req_slot);
        scan_slots(pk);
        pk->slot_gen++;
        g_req_result = e;
        if (e != 0) {
            strncpy(g_req_err, "slot_delete failed", sizeof(g_req_err) - 1);
        }
    }
    __atomic_store_n(&g_req_state, 2, __ATOMIC_RELEASE);
}

/* External Win32 Sleep declaration without pulling windows.h into main.c TU */
__declspec(dllimport) void __stdcall Sleep(unsigned long dwMilliseconds);

static int run_slot_req(int op, int kind, int slot_idx, const uint8_t *image, uint32_t len, int select_after, char *err_buf, int err_cap)
{
    /* Wait briefly if a previous request is winding down */
    for (int i = 0; i < 200 && __atomic_load_n(&g_req_state, __ATOMIC_ACQUIRE) != 0; i++) Sleep(5);
    if (__atomic_load_n(&g_req_state, __ATOMIC_ACQUIRE) != 0) {
        if (err_buf && err_cap > 0) strncpy(err_buf, "firmware busy", (size_t)err_cap - 1);
        return -99;
    }
    g_req_op = op;
    g_req_kind = kind;
    g_req_slot = slot_idx;
    g_req_select = select_after;
    g_req_data = image;
    g_req_len = len;
    g_req_result = 0;
    g_req_err[0] = 0;
    __atomic_store_n(&g_req_state, 1, __ATOMIC_RELEASE);

    for (int i = 0; i < 600; i++) {
        if (__atomic_load_n(&g_req_state, __ATOMIC_ACQUIRE) == 2) break;
        Sleep(5);
    }
    if (__atomic_load_n(&g_req_state, __ATOMIC_ACQUIRE) != 2) {
        __atomic_store_n(&g_req_state, 0, __ATOMIC_RELEASE);
        if (err_buf && err_cap > 0) strncpy(err_buf, "firmware timeout", (size_t)err_cap - 1);
        return -98;
    }
    int res = g_req_result;
    if (err_buf && err_cap > 0) {
        strncpy(err_buf, g_req_err, (size_t)err_cap - 1);
        err_buf[err_cap - 1] = 0;
    }
    __atomic_store_n(&g_req_state, 0, __ATOMIC_RELEASE);
    return res;
}

OS_EXPORT int os_import_slot(int kind, int slot_idx, const uint8_t *image, uint32_t len, int select_after, char *err_buf, int err_cap)
{
    return run_slot_req(1, kind, slot_idx, image, len, select_after, err_buf, err_cap);
}

OS_EXPORT int os_delete_slot(int kind, int slot_idx, char *err_buf, int err_cap)
{
    return run_slot_req(2, kind, slot_idx, NULL, 0, 0, err_buf, err_cap);
}

int sim_slot_name_impl(int kind, int slot_idx, char *name_buf, int cap)
{
    if (!name_buf || cap <= 0 || slot_idx < 0 || slot_idx >= SLOT_COUNT) return 0;
    const struct picker *pk = kind == SLOT_KIND_NAM ? &pk_nam : kind == SLOT_KIND_IR ? &pk_ir : NULL;
    if (!pk || !pk->slot[slot_idx].used) {
        name_buf[0] = 0;
        return 0;
    }
    strncpy(name_buf, pk->slot[slot_idx].name, (size_t)cap - 1);
    name_buf[cap - 1] = 0;
    return 1;
}
