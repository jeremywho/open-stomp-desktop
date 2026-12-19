/* Native Windows hardware-abstraction shim for Open Stomp firmware (openstomp_fw.dll).
 * Replaces Emscripten's firmware/sim/sim.c with real-time audio execution via proc(),
 * thread-safe GPIO/IRQ synchronization, and native Win32 QPC timing. */
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <process.h>
#include <setjmp.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>

#include "native_sim.h"
#include "rt.h"
#include "lcd.h"
#include "flash.h"
#include "audio.h"
#include "adc.h"
#include "power.h"
#include "mem.h"
#include "ble.h"
#include "usb_board.h"
#include "usb_audio.h"
#include "font8x16.h"
#include "fxmods.h"
#include "modfx.h"
#include "fx_host.h"
#include "fxstore.h"

/* Provided by native_sim_main.c */
extern int      fw_main_desktop(void);
extern uint32_t sim_dsp_cycles(void);
extern int      sim_dsp_tenths(void);
extern uint32_t sim_dsp_period(void);
extern void     sim_audio_block(void);
extern void     sim_poll_host_requests(void);
extern int      sim_slot_name_impl(int kind, int slot_idx, char *name_buf, int cap);

/* ---- High-resolution clock (QPC -> simulated 600 MHz DWT_CYCCNT) ------------------------------------------------- */
static LARGE_INTEGER g_qpc_freq;
static LARGE_INTEGER g_qpc_start;

static void clock_init_once(void)
{
    if (g_qpc_freq.QuadPart == 0) {
        QueryPerformanceFrequency(&g_qpc_freq);
        QueryPerformanceCounter(&g_qpc_start);
    }
}

static double now_ms(void)
{
    LARGE_INTEGER now;
    QueryPerformanceCounter(&now);
    return (double)(now.QuadPart - g_qpc_start.QuadPart) * 1000.0 / (double)g_qpc_freq.QuadPart;
}

static uint32_t cycles(void)
{
    double ms = now_ms();
    return (uint32_t)(uint64_t)(ms * (double)CYCLES_PER_MS);
}

/* ---- Reentrant IRQ spinlock (protects main.c's irq_off/on blocks vs audio callback) ------------------------------ */
static volatile LONG g_irq_lock = 0;
static __declspec(thread) int t_irq_depth = 0;

void sim_irq_off(void)
{
    if (t_irq_depth++ == 0) {
        while (InterlockedExchange(&g_irq_lock, 1) != 0) {
            YieldProcessor();
        }
    }
}

void sim_irq_on(void)
{
    if (t_irq_depth > 0 && --t_irq_depth == 0) {
        InterlockedExchange(&g_irq_lock, 0);
    }
}

uint32_t sim_irq_save(void)
{
    int prev = t_irq_depth;
    sim_irq_off();
    return (uint32_t)prev;
}

void sim_irq_restore(uint32_t pm)
{
    while (t_irq_depth > (int)pm) {
        sim_irq_on();
    }
}

/* ---- Registers (thread-safe open hash; GPIO DR_SET/CLEAR settled atomically) ------------------------------------- */
#define NREG 4096
static volatile LONG g_reg_insert_lock = 0;
static uint32_t reg_addr[NREG];
static volatile uint32_t reg_val[NREG];
static volatile LONG pin_in[3] = { -1, -1, -1 }; /* all high (released) */
static volatile LONG pin_is_in[3] = { 0, 0, 0 };

static volatile uint32_t *slot(uint32_t a)
{
    uint32_t h = (a >> 2) * 2654435761u % NREG;
    for (;;) {
        uint32_t cur = reg_addr[h];
        if (cur == a) return &reg_val[h];
        if (cur == 0) {
            while (InterlockedExchange(&g_reg_insert_lock, 1) != 0) YieldProcessor();
            if (reg_addr[h] == 0) {
                reg_addr[h] = a;
                InterlockedExchange(&g_reg_insert_lock, 0);
                return &reg_val[h];
            }
            InterlockedExchange(&g_reg_insert_lock, 0);
            if (reg_addr[h] == a) return &reg_val[h];
        }
        h = (h + 1) % NREG;
    }
}

static const uint32_t gpio_base[3] = { GPIO1_BASE, GPIO2_BASE, GPIO3_BASE };
static volatile uint32_t *g_gpio_dr[3];
static volatile uint32_t *g_gpio_set[3];
static volatile uint32_t *g_gpio_clr[3];

static void gpio_cache_init(void)
{
    for (int p = 0; p < 3; p++) {
        g_gpio_dr[p]  = slot(gpio_base[p]);
        g_gpio_set[p] = slot(gpio_base[p] + 0x84u);
        g_gpio_clr[p] = slot(gpio_base[p] + 0x88u);
    }
}

static void gpio_settle(void)
{
    for (int p = 0; p < 3; p++) {
        volatile uint32_t *dr  = g_gpio_dr[p]  ? g_gpio_dr[p]  : slot(gpio_base[p]);
        volatile uint32_t *set = g_gpio_set[p] ? g_gpio_set[p] : slot(gpio_base[p] + 0x84u);
        volatile uint32_t *clr = g_gpio_clr[p] ? g_gpio_clr[p] : slot(gpio_base[p] + 0x88u);
        if (*set == 0 && *clr == 0) continue;
        uint32_t s = (uint32_t)InterlockedExchange((volatile LONG *)set, 0);
        uint32_t c = (uint32_t)InterlockedExchange((volatile LONG *)clr, 0);
        if (s || c) {
            LONG oldv, newv;
            do {
                oldv = *(volatile LONG *)dr;
                newv = (LONG)(((uint32_t)oldv | s) & ~c);
            } while (InterlockedCompareExchange((volatile LONG *)dr, newv, oldv) != oldv);
        }
    }
}

volatile uint32_t *sim_reg(uint32_t a)
{
    gpio_settle();
    if (a == 0xE0001004u) {
        volatile uint32_t *r = slot(a);
        *r = cycles();
        return r;
    }
    for (int p = 0; p < 3; p++) {
        if (a == gpio_base[p]) {
            volatile uint32_t *dr = slot(a);
            uint32_t mask = (uint32_t)InterlockedCompareExchange(&pin_is_in[p], 0, 0);
            uint32_t in_v = (uint32_t)InterlockedCompareExchange(&pin_in[p], 0, 0);
            LONG oldv, newv;
            do {
                oldv = *(volatile LONG *)dr;
                newv = (LONG)(((uint32_t)oldv & ~mask) | (in_v & mask));
            } while (InterlockedCompareExchange((volatile LONG *)dr, newv, oldv) != oldv);
            return dr;
        }
    }
    return slot(a);
}

/* ---- 16 MB virtual NOR flash ------------------------------------------------------------------------------------- */
static uint8_t *g_flash = NULL;
volatile uint32_t flash_beat = 0, flash_busy = 0;
uint32_t flash_xip_base = 0, flash_xip_len = 0;
static uint32_t g_refused = 0;

const volatile char *sim_xip(uint32_t a)
{
    return (const volatile char *)(g_flash + ((a - 0x60000000u) & (FLASH_SIZE - 1)));
}

int flash_writable(uint32_t off, uint32_t len)
{
    return (off >= FLASH_WRITABLE_LO && off < FLASH_WRITABLE_HI && len <= FLASH_WRITABLE_HI - off) ||
           (off >= 0x00200000u && off < 0x00690000u && len <= 0x00690000u - off);
}

int flash_init(void) { return 0; }
int flash_jedec_id(uint32_t *id) { *id = 0xEF4018u; return 0; }
int flash_status(uint8_t sr[2]) { sr[0] = sr[1] = 0; return 0; }

int flash_read(uint32_t off, void *buf, uint32_t len)
{
    if (!g_flash || off >= FLASH_SIZE || len > FLASH_SIZE - off) return -1;
    memcpy(buf, g_flash + off, len);
    return 0;
}

int flash_erase_4k(uint32_t off)
{
    if (!g_flash || (off & 0xFFFu) || !flash_writable(off, 0x1000u)) { g_refused++; return -1; }
    memset(g_flash + off, 0xFF, 0x1000u);
    InterlockedIncrement((volatile LONG *)&flash_beat);
    return 0;
}

int flash_program(uint32_t off, const void *data, uint32_t len)
{
    if (!g_flash || !flash_writable(off, len)) { g_refused++; return -1; }
    const uint8_t *d = (const uint8_t *)data;
    for (uint32_t i = 0; i < len; i++) g_flash[off + i] &= d[i];
    InterlockedIncrement((volatile LONG *)&flash_beat);
    return 0;
}

uint32_t flash_refused(void) { return g_refused; }

int flash_same(uint32_t off, const void *data, uint32_t len)
{
    return g_flash && off < FLASH_SIZE && len <= FLASH_SIZE - off && !memcmp(g_flash + off, data, len);
}

/* ---- LCD framebuffer (320 x 240 RGB565 with pixel-level dirty tracking) ------------------------------------------ */
static uint16_t g_fb[LCD_W * LCD_H];
static int wx, wy, ww, wh, wcol, wrow;
static int g_fb_dirty = 1;
static volatile LONG g_fb_gen = 1;
struct lcd_stats lcd_st;

static inline void px(int x, int y, uint16_t c)
{
    if (x >= 0 && x < LCD_W && y >= 0 && y < LCD_H) {
        int idx = y * LCD_W + x;
        if (g_fb[idx] != c) {
            g_fb[idx] = c;
            g_fb_dirty = 1;
        }
    }
}

void lcd_init(void) {}
void lcd_fill(int x, int y, int w, int h, uint16_t color)
{
    if (x < 0) { w += x; x = 0; }
    if (y < 0) { h += y; y = 0; }
    if (x + w > LCD_W) w = LCD_W - x;
    if (y + h > LCD_H) h = LCD_H - y;
    for (int r = 0; r < h; r++) {
        uint16_t *row = g_fb + (y + r) * LCD_W + x;
        for (int i = 0; i < w; i++) {
            if (row[i] != color) {
                row[i] = color;
                g_fb_dirty = 1;
            }
        }
    }
}
void lcd_char(int x, int y, char c, uint16_t fg, uint16_t bg, int scale)
{
    if (x < 0 || y < 0 || x + 8 * scale > LCD_W || y + 16 * scale > LCD_H) return;
    if (c < 0x20 || c > 0x7E) c = '?';
    const uint8_t *g = font8x16[c - 0x20];
    for (int row = 0; row < 16 * scale; row++)
        for (int col = 0; col < 8 * scale; col++)
            px(x + col, y + row, (g[row / scale] >> (7 - col / scale)) & 1 ? fg : bg);
}
void lcd_text(int x, int y, const char *s, uint16_t fg, uint16_t bg, int scale)
{
    for (; *s; s++, x += 8 * scale) lcd_char(x, y, *s, fg, bg, scale);
}
void lcd_window(int x, int y, int w, int h) { wx = x; wy = y; ww = w; wh = h; wcol = wrow = 0; }
void lcd_put(uint16_t c)
{
    if (wrow < wh) px(wx + wcol, wy + wrow, c);
    if (++wcol == ww) { wcol = 0; wrow++; }
}
int lcd_framebuffer_on(void) { return 1; }
void lcd_flush(void)
{
    if (g_fb_dirty) {
        g_fb_dirty = 0;
        InterlockedIncrement(&g_fb_gen);
    }
}
void lcd_flush_sync(void) { lcd_flush(); }
int lcd_idle(void) { return 1; }
const volatile uint16_t *lcd_fb(void) { return g_fb; }
uint32_t lcd_band_sum(int band)
{
    if (band < 0 || band >= LCD_H / LCD_BAND) return 0;
    const uint32_t *w = (const uint32_t *)(g_fb + band * LCD_BAND * LCD_W);
    uint32_t h = 2166136261u;
    for (int i = 0; i < LCD_BAND * LCD_W / 2; i++) h = (h ^ w[i]) * 16777619u;
    return h;
}
void lcd_set_whole(int on) { (void)on; }
void lcd_set_dma(int on) { (void)on; }
void lcd_set_diff(int on) { (void)on; }
int res_ok(void) { return 1; }

/* ---- ADC: master knob & expression pedal ------------------------------------------------------------------------- */
static volatile LONG g_adc[16] = {
    0, 3100, 0, 3400, 0, 0, 0, 0,
    0, 0, 0, 0, 3100, 0, 0, 0
};
int adc_init(int set_pins) { (void)set_pins; return 0; }
int adc_read(unsigned ch) { return ch < 16 ? (int)InterlockedCompareExchange(&g_adc[ch], 0, 0) : -1; }

/* ---- Edit knob encoder & LEDs ------------------------------------------------------------------------------------ */
static volatile LONG g_enc_port = 0, g_enc_a = 9, g_enc_b = 10;
static volatile LONG g_enc_pending = 0;
static int g_enc_phase = 0, g_enc_hold = 0;

static void enc_step(void)
{
    static const uint8_t cw[4][2]  = {{1, 1}, {0, 1}, {0, 0}, {1, 0}};
    static const uint8_t ccw[4][2] = {{1, 0}, {0, 0}, {0, 1}, {1, 1}};
    LONG pend = InterlockedCompareExchange(&g_enc_pending, 0, 0);
    if (!pend) return;
    if (g_enc_hold) { g_enc_hold--; return; }
    const uint8_t *s = pend > 0 ? cw[g_enc_phase] : ccw[g_enc_phase];
    int p = (int)g_enc_port, a = (int)g_enc_a, b = (int)g_enc_b;
    uint32_t m = (1u << a) | (1u << b);
    uint32_t v = ((uint32_t)s[0] << a) | ((uint32_t)s[1] << b);
    InterlockedOr(&pin_is_in[p], (LONG)m);
    LONG oldv, newv;
    do {
        oldv = pin_in[p];
        newv = (LONG)(((uint32_t)oldv & ~m) | v);
    } while (InterlockedCompareExchange(&pin_in[p], newv, oldv) != oldv);
    g_enc_hold = 1;
    if (++g_enc_phase == 4) {
        g_enc_phase = 0;
        InterlockedExchangeAdd(&g_enc_pending, pend > 0 ? -1 : 1);
    }
}

/* Fast non-atomic LED accumulators (written only inside sim_irq_off; reset requested via atomic flag).
 * Avoids ~144,000 atomic LOCK XADD ops/sec on the RT audio thread! */
static uint32_t g_lit_n[96];
static uint32_t g_lit_ticks = 0;
static volatile LONG g_lit_reset_req = 0;

/* Only the 12 actual hardware LED pins on Dual Stomp / Lite (8 module LEDs + 4 footswitch PWM channels). */
static const struct { uint8_t port; uint8_t bit; } g_led_pins[12] = {
    {0, 11}, {0, 17}, {0, 21},          /* GPIO1: DEL, MOD, AMP */
    {1,  4}, {1,  7}, {1,  9}, {1, 11}, /* GPIO2: FS L yellow/blue, FS R blue/yellow */
    {1, 14}, {1, 23}, {1, 26}, {1, 27}, /* GPIO2: REV, OD, GATE, CAB */
    {2, 17},                            /* GPIO3: EQ */
};

static void lights_count(void)
{
    if (InterlockedExchange(&g_lit_reset_req, 0) != 0) {
        for (int i = 0; i < 12; i++) {
            g_lit_n[g_led_pins[i].port * 32 + g_led_pins[i].bit] = 0;
        }
        g_lit_ticks = 0;
    }
    gpio_settle();
    uint32_t dr[3] = {
        g_gpio_dr[0] ? *g_gpio_dr[0] : 0u,
        g_gpio_dr[1] ? *g_gpio_dr[1] : 0u,
        g_gpio_dr[2] ? *g_gpio_dr[2] : 0u,
    };
    for (int i = 0; i < 12; i++) {
        int p = g_led_pins[i].port;
        int b = g_led_pins[i].bit;
        g_lit_n[p * 32 + b] += (dr[p] >> b) & 1u;
    }
    g_lit_ticks++;
}

/* ---- Live Audio Engine Bridge ------------------------------------------------------------------------------------ */
static audio_proc_fn  g_proc1 = NULL;
static audio_proc2_fn g_proc2 = NULL;
static void (*g_tick)(void) = NULL;
static float g_aux_zero[AUDIO_BLOCK_MAX];

static volatile LONG g_dsp_pause = 0;
static volatile LONG g_in_proc   = 0;
static volatile LONG g_uncapped_dsp = 0;
static volatile LONG g_audio_ready = 0;
static volatile LONGLONG g_last_audio_qpc = 0;

/* Live stats updated on audio thread, read by main.c (audio_take) and GUI (os_get_meters) */
static volatile LONG g_stat_lock = 0;
static uint32_t g_st_in_peak = 0;
static uint32_t g_st_out_peak = 0;
static uint32_t g_st_dsp_cyc = 0;
static uint32_t g_st_dsp_cyc_max = 0;
static uint32_t g_st_blocks = 0;

static volatile LONG g_meter_lock = 0;
static float g_mtr_in = 0.0f, g_mtr_ol = 0.0f, g_mtr_or = 0.0f;
static float g_mtr_cpu_pct = 0.0f;
static uint64_t g_mtr_blocks = 0;

/* Residual staging buffer if ASIO block size is ever not a multiple of 32 */
static float g_rem_in[32];
static float g_rem_ol[32];
static float g_rem_or[32];
static int   g_rem_in_n = 0;
static int   g_rem_out_pos = 32;

int audio_init(void) { return 0; }
void audio_start_block(int block) { (void)block; InterlockedExchange(&g_audio_ready, 1); }
void audio_set_processor(audio_proc_fn fn) { g_proc1 = fn; g_proc2 = NULL; }
void audio_set_processor2(audio_proc2_fn fn) { g_proc2 = fn; }
void audio_aux(const float **l, const float **r) { *l = g_aux_zero; *r = g_aux_zero; }
void audio_set_tick(void (*fn)(void)) { g_tick = fn; }
void audio_set_watch(void (*fn)(const uint32_t *frame, uint32_t exc_return)) { (void)fn; }
void audio_monitor(int ch) { (void)ch; }
void audio_set_gain(float g) { (void)g; }
void audio_shed(void) {}
uint32_t audio_busy_cycles(void) { return 0; }

void audio_dsp_pause(int on)
{
    if (on) {
        InterlockedExchange(&g_dsp_pause, 1);
        /* Wait until any in-flight proc() finishes on the audio thread. */
        while (InterlockedCompareExchange(&g_in_proc, 0, 0) != 0) {
            YieldProcessor();
        }
    } else {
        InterlockedExchange(&g_dsp_pause, 0);
    }
}

void audio_take(struct audio_stats *out)
{
    memset(out, 0, sizeof *out);
    while (InterlockedExchange(&g_stat_lock, 1) != 0) YieldProcessor();
    out->peak[0] = g_st_in_peak;
    out->out_peak = g_st_out_peak;
    out->blocks = g_st_blocks;
    uint32_t real_cyc = g_st_dsp_cyc;
    uint32_t real_max = g_st_dsp_cyc_max;
    g_st_in_peak = 0;
    g_st_out_peak = 0;
    g_st_dsp_cyc_max = 0;
    InterlockedExchange(&g_stat_lock, 0);

    if (InterlockedCompareExchange(&g_uncapped_dsp, 0, 0) != 0) {
        out->dsp_cycles = real_cyc;
        out->dsp_cycles_max = real_max;
    } else {
        uint32_t est = sim_dsp_cycles();
        out->dsp_cycles = est;
        out->dsp_cycles_max = est;
    }
}

void audio_take_counters(struct audio_stats *out)
{
    memset(out, 0, sizeof *out);
    out->blocks = g_st_blocks;
}

void usb_audio_record(const float *l, const float *r, int n) { (void)l; (void)r; (void)n; }
void usb_audio_play(float *l, float *r, int n)
{
    if (l && n > 0) memset(l, 0, (size_t)n * sizeof(float));
    if (r && n > 0) memset(r, 0, (size_t)n * sizeof(float));
}
void usb_audio_get_stats(struct usb_audio_stats *s) { memset(s, 0, sizeof *s); }

static void run_one_32(const float *in32, float *ol32, float *or32)
{
    float in_pk = 0.0f;
    for (int i = 0; i < 32; i++) {
        float a = fabsf(in32[i]);
        if (a > in_pk) in_pk = a;
    }

    int paused = InterlockedCompareExchange(&g_dsp_pause, 0, 0) != 0;
    int ran = 0;
    LARGE_INTEGER t0, t1;
    t0.QuadPart = 0;
    t1.QuadPart = 0;

    if (!paused && InterlockedCompareExchange(&g_audio_ready, 0, 0) != 0 && (g_proc2 || g_proc1)) {
        InterlockedExchange(&g_in_proc, 1);
        /* Dekker re-check after publishing g_in_proc = 1 */
        if (InterlockedCompareExchange(&g_dsp_pause, 0, 0) == 0) {
            QueryPerformanceCounter(&t0);
            sim_irq_off();
            if (g_proc2) {
                g_proc2(in32, ol32, or32, 32);
            } else {
                g_proc1(in32, ol32, 32);
                memcpy(or32, ol32, 32 * sizeof(float));
            }
            enc_step();
            if (g_tick) g_tick();
            lights_count();
            sim_irq_on();
            QueryPerformanceCounter(&t1);
            ran = 1;
        }
        InterlockedExchange(&g_in_proc, 0);
    }

    if (!ran) {
        memset(ol32, 0, 32 * sizeof(float));
        memset(or32, 0, 32 * sizeof(float));
        if (g_tick) {
            sim_irq_off();
            enc_step();
            g_tick();
            lights_count();
            sim_irq_on();
        }
    }

    float ol_pk = 0.0f, or_pk = 0.0f;
    for (int i = 0; i < 32; i++) {
        /* Sanitize any non-finite output before hitting DAC */
        float l = ol32[i], r = or32[i];
        if (!isfinite(l)) l = 0.0f;
        if (!isfinite(r)) r = 0.0f;
        if (l > 1.0f) l = 1.0f; else if (l < -1.0f) l = -1.0f;
        if (r > 1.0f) r = 1.0f; else if (r < -1.0f) r = -1.0f;
        ol32[i] = l;
        or32[i] = r;
        float al = fabsf(l), ar = fabsf(r);
        if (al > ol_pk) ol_pk = al;
        if (ar > or_pk) or_pk = ar;
    }

    float cpu_pct = 0.0f;
    uint32_t real_cyc = 0;
    if (ran && g_qpc_freq.QuadPart > 0) {
        double dt_s = (double)(t1.QuadPart - t0.QuadPart) / (double)g_qpc_freq.QuadPart;
        double budget_s = 32.0 / 48000.0;
        cpu_pct = (float)(dt_s / budget_s * 100.0);
        double frac = dt_s / budget_s;
        if (frac > 2.0) frac = 2.0;
        real_cyc = (uint32_t)(frac * (double)sim_dsp_period());
    }

    uint32_t in_q31  = (uint32_t)(in_pk > 1.0f ? 2147483647.0 : in_pk * 2147483647.0);
    float out_max = ol_pk > or_pk ? ol_pk : or_pk;
    uint32_t out_q31 = (uint32_t)(out_max > 1.0f ? 2147483647.0 : out_max * 2147483647.0);

    if (InterlockedExchange(&g_stat_lock, 1) == 0) {
        if (in_q31 > g_st_in_peak) g_st_in_peak = in_q31;
        if (out_q31 > g_st_out_peak) g_st_out_peak = out_q31;
        g_st_dsp_cyc = real_cyc;
        if (real_cyc > g_st_dsp_cyc_max) g_st_dsp_cyc_max = real_cyc;
        g_st_blocks++;
        InterlockedExchange(&g_stat_lock, 0);
    }

    if (InterlockedExchange(&g_meter_lock, 1) == 0) {
        if (in_pk > g_mtr_in) g_mtr_in = in_pk;
        if (ol_pk > g_mtr_ol) g_mtr_ol = ol_pk;
        if (or_pk > g_mtr_or) g_mtr_or = or_pk;
        g_mtr_cpu_pct = g_mtr_cpu_pct * 0.92f + cpu_pct * 0.08f;
        g_mtr_blocks++;
        InterlockedExchange(&g_meter_lock, 0);
    }
}

OS_EXPORT void os_process_block(const float *in_mono, float *out_l, float *out_r, int frames)
{
    if (frames <= 0 || !out_l || !out_r) return;
    LARGE_INTEGER now;
    QueryPerformanceCounter(&now);
    InterlockedExchange64(&g_last_audio_qpc, now.QuadPart);

    /* Fast path: exact multiple of 32 frames and no residual samples -> zero extra latency */
    if ((frames & 31) == 0 && g_rem_in_n == 0 && g_rem_out_pos == 32) {
        static const float z32[32] = {0};
        for (int off = 0; off < frames; off += 32) {
            run_one_32(in_mono ? in_mono + off : z32, out_l + off, out_r + off);
        }
        return;
    }

    /* General path for arbitrary buffer sizes */
    for (int i = 0; i < frames; i++) {
        g_rem_in[g_rem_in_n++] = in_mono ? in_mono[i] : 0.0f;
        if (g_rem_in_n == 32) {
            run_one_32(g_rem_in, g_rem_ol, g_rem_or);
            g_rem_in_n = 0;
            g_rem_out_pos = 0;
        }
        if (g_rem_out_pos < 32) {
            out_l[i] = g_rem_ol[g_rem_out_pos];
            out_r[i] = g_rem_or[g_rem_out_pos];
            g_rem_out_pos++;
        } else {
            out_l[i] = 0.0f;
            out_r[i] = 0.0f;
        }
    }
}

/* ---- Effect modules (built-in engines are compiled in via fx_host_builtin.cpp) ----------------------------------- */
volatile uint32_t fxmods_fails = 0;
volatile float fxmods_bpm = 120.0f;
volatile int fxmods_fail_slot = 0;
int fxmods_init(void) { return 1; }
int fxmods_poll(void) { return 0; }
void fxmods_slot(int slot_id, struct fxmods_info *o)
{
    memset(o, 0, sizeof *o);
    o->state = fxh_state(slot_id);
    o->type = fxh_type(slot_id);
    o->name = "";
}
const char *fxmods_why(int why) { (void)why; return ""; }
uint32_t fxmods_code_free(void) { return 0; }
uint32_t fxmods_code_size(void) { return 0; }
void fxmods_reload(void) {}
uint32_t fxmods_ram_room(int kind) { (void)kind; return 0; }
int fxreg_build(void) { return 0; }
int fxreg_count(void) { return 0; }
const struct fxreg *fxreg_at(int i) { (void)i; return NULL; }
uint32_t fxreg_gen(void) { return 1; }
const struct fxreg *fxreg_play(int kind, int32_t val, const uint8_t **file, uint32_t *flash_off)
{ (void)kind; (void)val; *file = NULL; *flash_off = 0; return NULL; }
const struct fxreg *fxreg_find(int kind, int32_t val) { (void)kind; (void)val; return NULL; }
const char *fxreg_knob_label(const struct fxreg *r, int knob, int i) { (void)r; (void)knob; (void)i; return "?"; }
const char *fxstore_put(const uint8_t *f, uint32_t len, const struct fxreg **got) { (void)f; (void)len; *got = NULL; return "not here"; }
const char *fxstore_del(uint32_t num) { (void)num; return "not here"; }
const char *fxstore_restore(uint32_t num) { (void)num; return NULL; }
int fxstore_used(void) { return 0; }
void modfx_tick(uint32_t *frame, uint32_t exc_return) { (void)frame; (void)exc_return; }

/* ---- Power, memory, BLE stubs ------------------------------------------------------------------------------------ */
static struct power_status pw = { .pct = 100, .pct_now = 100, .mv = 4200, .adc10 = 2048 };
void power_set_bat_ch(unsigned ch) { (void)ch; }
void power_update(uint32_t ms, int host, int allow_host) { (void)ms; (void)host; (void)allow_host; }
const struct power_status *power_get(void) { return &pw; }
void power_set_exact(int on) { (void)on; }
int sdram_mem(int region, uint32_t base, int type) { (void)region; (void)base; (void)type; return 0; }
int mpu_region(int region, uint32_t base, int size_log2, int type) { (void)region; (void)base; (void)size_log2; (void)type; return 0; }
void dcache_set(int on) { (void)on; }
int dcache_enabled(void) { return 1; }
void dcache_clean(const volatile void *p, uint32_t bytes) { (void)p; (void)bytes; }
void dcache_clean_inval_all(void) {}
void dcache_inval(const volatile void *p, uint32_t bytes) { (void)p; (void)bytes; }
void icache_on(void) {}
void icache_inval(void) {}
struct ble_stats ble_st;
volatile uint32_t ble_beat = 0;
void ble_set_power_pin(uint32_t port, uint32_t bit) { (void)port; (void)bit; }
void ble_init(void) {}
void ble_power(int on, uint32_t ms) { (void)on; (void)ms; }
int ble_state(void) { return BLE_OFF; }
int ble_midi(uint8_t p[4], uint32_t ms) { (void)p; (void)ms; return 0; }
void ble_send(const uint8_t *p, int n) { (void)p; (void)n; }
int ble_host(void) { return 0; }
int ble_read_line(char *buf, int cap) { (void)buf; (void)cap; return 0; }
int ble_read_raw(uint8_t *buf, int cap) { (void)buf; (void)cap; return 0; }
int ble_text(const char *s) { (void)s; return 0; }
int ble_status_text(const char *s) { (void)s; return 0; }
uint32_t ble_text_max(void) { return 0; }
volatile uint32_t ble_syncs = 0;
uint32_t ble_room(void) { return 0; }
void ble_tick(void) {}
void ble_at(const char *cmd) { (void)cmd; }
int ble_raw(char *o) { *o = 0; return 0; }
uint32_t ble_rate(uint32_t bps) { return bps; }
int ble_burst(int n) { return n; }
int ble_log(char *o, int max) { (void)max; *o = 0; return 0; }
const uint32_t __image_end[1] = { 0 };

/* ---- USB console ring (thread-safe) ------------------------------------------------------------------------------ */
static CRITICAL_SECTION g_usb_cs;
static int g_usb_cs_init = 0;
static char g_in_q[4096], g_out_q[16384];
static int g_in_n = 0, g_out_n = 0;

static void usb_cs_ensure(void)
{
    if (!g_usb_cs_init) {
        InitializeCriticalSection(&g_usb_cs);
        g_usb_cs_init = 1;
    }
}

void usb_init(void) { usb_cs_ensure(); }
int usb_connected(void) { return 1; }
int usb_host_present(void) { return 1; }

void usb_write(const char *s)
{
    usb_cs_ensure();
    EnterCriticalSection(&g_usb_cs);
    int n = (int)strlen(s);
    if (n > (int)sizeof g_out_q - 1 - g_out_n) n = (int)sizeof g_out_q - 1 - g_out_n;
    if (n > 0) {
        memcpy(g_out_q + g_out_n, s, (size_t)n);
        g_out_n += n;
        g_out_q[g_out_n] = 0;
    }
    LeaveCriticalSection(&g_usb_cs);
}

int usb_read_line(char *buf, int cap)
{
    usb_cs_ensure();
    EnterCriticalSection(&g_usb_cs);
    char *nl = (char *)memchr(g_in_q, '\n', (size_t)g_in_n);
    if (!nl) {
        LeaveCriticalSection(&g_usb_cs);
        return 0;
    }
    int len = (int)(nl - g_in_q);
    int k = len < cap - 1 ? len : cap - 1;
    memcpy(buf, g_in_q, (size_t)k);
    buf[k] = 0;
    if (k && buf[k - 1] == '\r') buf[k - 1] = 0;
    memmove(g_in_q, nl + 1, (size_t)(g_in_n - len - 1));
    g_in_n -= len + 1;
    LeaveCriticalSection(&g_usb_cs);
    return 1;
}

int usb_read_raw(uint8_t *buf, int cap) { (void)buf; (void)cap; return 0; }
int usb_midi_mounted(void) { return 0; }
int usb_midi_read(uint8_t pkt[4]) { (void)pkt; return 0; }
int usb_midi_write(const uint8_t pkt[4]) { (void)pkt; return 0; }

/* ---- Firmware worker thread & main-loop yield point -------------------------------------------------------------- */
static HANDLE g_fw_thread = NULL;
static jmp_buf g_quit_jmp;
static volatile LONG g_quit = 0;
static double g_tick_t = 0.0, g_yield_t = 0.0;

void usb_task(void)
{
    if (InterlockedCompareExchange(&g_quit, 0, 0) != 0) {
        longjmp(g_quit_jmp, 1);
    }

    /* Handle any synchronous host slot import/delete requests safely on the firmware thread */
    sim_poll_host_requests();

    double now = now_ms();

    /* If live ASIO audio hasn't ticked in the last 50 ms, drive input_tick at 1500 Hz from here
     * so controls and UI stay responsive even before an audio device is opened. */
    LARGE_INTEGER qnow;
    QueryPerformanceCounter(&qnow);
    LONGLONG last_a = InterlockedCompareExchange64(&g_last_audio_qpc, 0, 0);
    double since_audio_ms = last_a > 0
        ? (double)(qnow.QuadPart - last_a) * 1000.0 / (double)g_qpc_freq.QuadPart
        : 1000.0;

    if (since_audio_ms > 50.0 && g_tick) {
        int n = (int)((now - g_tick_t) * 1.5);
        if (n > 40) { n = 40; g_tick_t = now; }
        else g_tick_t += (double)n / 1.5;
        if (n > 0) {
            sim_irq_off();
            while (n-- > 0) {
                enc_step();
                sim_audio_block();
                g_tick();
                lights_count();
            }
            sim_irq_on();
        }
    } else {
        g_tick_t = now;
    }

    /* Publish any direct framebuffer writes (e.g. startup lcd_text before lcd_flush). */
    lcd_flush();

    /* Yield cleanly EVERY pass (main.c only polls inputs at 100 Hz and redraws LCD at 20 Hz).
     * Previously spinning for 2 ms before Sleep(2) burned ~47% of a CPU core doing nothing. */
    Sleep(g_in_n > 0 ? 1 : 8);
    g_yield_t = now_ms();
}

static unsigned __stdcall fw_thread_proc(void *arg)
{
    (void)arg;
    if (setjmp(g_quit_jmp) == 0) {
        fw_main_desktop();
    }
    return 0;
}

/* ---- Exported C ABI for desktop host ----------------------------------------------------------------------------- */
OS_EXPORT uint8_t *os_flash_ptr(void)
{
    if (!g_flash) {
        g_flash = (uint8_t *)malloc(FLASH_SIZE);
        if (g_flash) memset(g_flash, 0xFF, FLASH_SIZE);
    }
    return g_flash;
}

OS_EXPORT uint32_t os_flash_size(void) { return FLASH_SIZE; }
OS_EXPORT uint32_t os_flash_beat(void) { return (uint32_t)InterlockedCompareExchange((volatile LONG *)&flash_beat, 0, 0); }

OS_EXPORT void os_set_enc(int port, int a, int b)
{
    g_enc_port = port - 1;
    g_enc_a = a;
    g_enc_b = b;
}

OS_EXPORT int os_start(void)
{
    clock_init_once();
    usb_cs_ensure();
    gpio_cache_init();
    if (!os_flash_ptr()) return -1;

    g_tick_t = g_yield_t = now_ms();
    *slot(0x400D8000u) = 100; /* ARM PLL x100 / 2 = 600 MHz */
    *slot(0x400FC010u) = 1;
    *slot(GPIO2_BASE + 4u) |= (1u << 7) | (1u << 9);
    *slot(0x401F813Cu + 4u * 7u) = 5;
    *slot(0x401F813Cu + 4u * 9u) = 5;

    InterlockedExchange(&g_quit, 0);
    InterlockedExchange(&g_audio_ready, 0);
    g_fw_thread = (HANDLE)_beginthreadex(NULL, 1024 * 1024, fw_thread_proc, NULL, 0, NULL);
    if (!g_fw_thread) return -2;

    /* Wait up to 2 s for firmware init (presets/slots/dsp_init/audio_start_block) */
    for (int i = 0; i < 400; i++) {
        if (InterlockedCompareExchange(&g_audio_ready, 0, 0) != 0) break;
        Sleep(5);
    }
    return 0;
}

OS_EXPORT void os_stop(void)
{
    InterlockedExchange(&g_dsp_pause, 1);
    InterlockedExchange(&g_quit, 1);
    if (g_fw_thread) {
        WaitForSingleObject(g_fw_thread, 2000);
        CloseHandle(g_fw_thread);
        g_fw_thread = NULL;
    }
    if (g_flash) {
        free(g_flash);
        g_flash = NULL;
    }
    if (g_usb_cs_init) {
        DeleteCriticalSection(&g_usb_cs);
        g_usb_cs_init = 0;
    }
}

OS_EXPORT void os_pin(int port, int bit, int low)
{
    if (port < 1 || port > 3 || bit < 0 || bit > 31) return;
    uint32_t m = 1u << bit;
    InterlockedOr(&pin_is_in[port - 1], (LONG)m);
    if (low) InterlockedAnd(&pin_in[port - 1], (LONG)~m);
    else     InterlockedOr(&pin_in[port - 1], (LONG)m);
}

OS_EXPORT void os_turn(int steps)
{
    InterlockedExchangeAdd(&g_enc_pending, (LONG)steps);
}

OS_EXPORT void os_adc(int ch, int val)
{
    if (ch < 0 || ch >= 16) return;
    if (val < 0) val = 0;
    if (val > 4095) val = 4095;
    InterlockedExchange(&g_adc[ch], (LONG)val);
}

OS_EXPORT void os_set_dsp_mode(int uncapped_desktop)
{
    InterlockedExchange(&g_uncapped_dsp, uncapped_desktop ? 1 : 0);
}

OS_EXPORT const uint16_t *os_fb(void) { return g_fb; }
OS_EXPORT uint32_t os_fb_gen(void)
{
    return (uint32_t)InterlockedCompareExchange(&g_fb_gen, 0, 0);
}

OS_EXPORT void os_copy_fb_rgba(uint8_t *dst_rgba)
{
    if (!dst_rgba) return;
    for (int i = 0; i < LCD_W * LCD_H; i++) {
        uint16_t v = g_fb[i];
        dst_rgba[i * 4 + 0] = (uint8_t)(((v >> 8) & 0xF8u) | (v >> 13));
        dst_rgba[i * 4 + 1] = (uint8_t)(((v >> 3) & 0xFCu) | ((v >> 9) & 3u));
        dst_rgba[i * 4 + 2] = (uint8_t)(((v << 3) & 0xF8u) | ((v >> 2) & 7u));
        dst_rgba[i * 4 + 3] = 255u;
    }
}

OS_EXPORT int os_lit(int port, int bit)
{
    uint32_t ticks = g_lit_ticks;
    if (port < 1 || port > 3 || bit < 0 || bit > 31 || ticks == 0) return 0;
    uint32_t n = g_lit_n[(port - 1) * 32 + bit];
    int pm = (int)((uint64_t)n * 1000u / ticks);
    return pm > 1000 ? 1000 : pm;
}

OS_EXPORT void os_lit_reset(void)
{
    InterlockedExchange(&g_lit_reset_req, 1);
}

OS_EXPORT int os_lit_ticks(void)
{
    return (int)g_lit_ticks;
}

OS_EXPORT void os_send(const char *line)
{
    if (!line) return;
    usb_cs_ensure();
    EnterCriticalSection(&g_usb_cs);
    int n = (int)strlen(line);
    if (n + 1 <= (int)sizeof g_in_q - g_in_n) {
        memcpy(g_in_q + g_in_n, line, (size_t)n);
        g_in_q[g_in_n + n] = '\n';
        g_in_n += n + 1;
    }
    LeaveCriticalSection(&g_usb_cs);
}

OS_EXPORT int os_read_out(char *dst, int cap)
{
    if (!dst || cap <= 0) return 0;
    usb_cs_ensure();
    EnterCriticalSection(&g_usb_cs);
    int n = g_out_n < cap - 1 ? g_out_n : cap - 1;
    if (n > 0) {
        memcpy(dst, g_out_q, (size_t)n);
        memmove(g_out_q, g_out_q + n, (size_t)(g_out_n - n));
        g_out_n -= n;
        g_out_q[g_out_n] = 0;
    }
    dst[n] = 0;
    LeaveCriticalSection(&g_usb_cs);
    return n;
}

OS_EXPORT void os_get_meters(os_meter_snapshot *out)
{
    if (!out) return;
    while (InterlockedExchange(&g_meter_lock, 1) != 0) YieldProcessor();
    out->in_peak = g_mtr_in;
    out->out_l_peak = g_mtr_ol;
    out->out_r_peak = g_mtr_or;
    out->real_cpu_pct = g_mtr_cpu_pct;
    out->blocks = g_mtr_blocks;
    g_mtr_in = 0.0f;
    g_mtr_ol = 0.0f;
    g_mtr_or = 0.0f;
    InterlockedExchange(&g_meter_lock, 0);

    out->est_pedal_pct = (float)sim_dsp_tenths() * 0.1f;
    out->dsp_paused = InterlockedCompareExchange(&g_dsp_pause, 0, 0) != 0;
}

OS_EXPORT int os_slot_name(int kind, int slot_idx, char *name_buf, int cap)
{
    return sim_slot_name_impl(kind, slot_idx, name_buf, cap);
}
