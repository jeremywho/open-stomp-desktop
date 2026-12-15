#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include "asio_engine.h"

#include <windows.h>
#include <objbase.h>
#include <avrt.h>
#include <xmmintrin.h>
#include <pmmintrin.h>

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

#include "asiosys.h"
#include "asio.h"
#include "asiodrivers.h"

extern AsioDrivers *asioDrivers;
bool loadAsioDriver(char *name);

namespace {

static AsioDrivers *ensure_drivers() {
    if (!asioDrivers) asioDrivers = new AsioDrivers();
    return asioDrivers;
}

static void write_err(char *buf, int cap, const char *msg) {
    if (!buf || cap <= 0) return;
    std::strncpy(buf, msg ? msg : "", static_cast<size_t>(cap - 1));
    buf[cap - 1] = '\0';
}

/* ---- ASIO sample format conversion (covers Int16/24/32 LSB/MSB, Float32/64 LSB/MSB) ---- */
static uint16_t rd_u16(const uint8_t *p, bool le) noexcept {
    return le ? static_cast<uint16_t>(p[0] | (uint16_t(p[1]) << 8))
              : static_cast<uint16_t>((uint16_t(p[0]) << 8) | p[1]);
}
static uint32_t rd_u24(const uint8_t *p, bool le) noexcept {
    return le ? (uint32_t(p[0]) | (uint32_t(p[1]) << 8) | (uint32_t(p[2]) << 16))
              : ((uint32_t(p[0]) << 16) | (uint32_t(p[1]) << 8) | uint32_t(p[2]));
}
static uint32_t rd_u32(const uint8_t *p, bool le) noexcept {
    return le ? (uint32_t(p[0]) | (uint32_t(p[1]) << 8) | (uint32_t(p[2]) << 16) | (uint32_t(p[3]) << 24))
              : ((uint32_t(p[0]) << 24) | (uint32_t(p[1]) << 16) | (uint32_t(p[2]) << 8) | uint32_t(p[3]));
}
static uint64_t rd_u64(const uint8_t *p, bool le) noexcept {
    uint64_t v = 0;
    if (le) { for (int i = 7; i >= 0; --i) v = (v << 8) | p[i]; }
    else    { for (int i = 0; i < 8; ++i)  v = (v << 8) | p[i]; }
    return v;
}
static void wr_uint(uint8_t *p, uint64_t v, int bytes, bool le) noexcept {
    for (int i = 0; i < bytes; ++i) {
        p[le ? i : (bytes - 1 - i)] = static_cast<uint8_t>(v >> (i * 8));
    }
}
static int32_t sext24(uint32_t v) noexcept {
    return (v & 0x00800000u) ? static_cast<int32_t>(v | 0xFF000000u) : static_cast<int32_t>(v);
}
static int64_t f_to_signed(float s, int bits) noexcept {
    const int64_t hi = (int64_t{1} << (bits - 1)) - 1;
    const int64_t lo = -(int64_t{1} << (bits - 1));
    if (!(s == s)) return 0;
    if (s >= 1.0f) return hi;
    if (s <= -1.0f) return lo;
    return static_cast<int64_t>(std::llround(static_cast<double>(s) * static_cast<double>(hi)));
}

static size_t sample_stride(ASIOSampleType t) noexcept {
    switch (t) {
        case ASIOSTInt16LSB: case ASIOSTInt16MSB: return 2;
        case ASIOSTInt24LSB: case ASIOSTInt24MSB: return 3;
        case ASIOSTInt32LSB: case ASIOSTInt32MSB:
        case ASIOSTFloat32LSB: case ASIOSTFloat32MSB: return 4;
        case ASIOSTFloat64LSB: case ASIOSTFloat64MSB: return 8;
        default: return 0;
    }
}

static float read_sample(const void *buf, long idx, ASIOSampleType t) noexcept {
    const size_t stride = sample_stride(t);
    if (!buf || stride == 0 || idx < 0) return 0.0f;
    const auto *p = static_cast<const uint8_t *>(buf) + static_cast<size_t>(idx) * stride;
    switch (t) {
        case ASIOSTInt16LSB: return static_cast<int16_t>(rd_u16(p, true)) / 32768.0f;
        case ASIOSTInt16MSB: return static_cast<int16_t>(rd_u16(p, false)) / 32768.0f;
        case ASIOSTInt24LSB: return static_cast<float>(sext24(rd_u24(p, true)) / 8388608.0);
        case ASIOSTInt24MSB: return static_cast<float>(sext24(rd_u24(p, false)) / 8388608.0);
        case ASIOSTInt32LSB: return static_cast<float>(static_cast<int32_t>(rd_u32(p, true)) / 2147483648.0);
        case ASIOSTInt32MSB: return static_cast<float>(static_cast<int32_t>(rd_u32(p, false)) / 2147483648.0);
        case ASIOSTFloat32LSB: case ASIOSTFloat32MSB: {
            uint32_t bits = rd_u32(p, t == ASIOSTFloat32LSB);
            float v; std::memcpy(&v, &bits, 4); return v;
        }
        case ASIOSTFloat64LSB: case ASIOSTFloat64MSB: {
            uint64_t bits = rd_u64(p, t == ASIOSTFloat64LSB);
            double v; std::memcpy(&v, &bits, 8); return static_cast<float>(v);
        }
        default: return 0.0f;
    }
}

static void write_sample(void *buf, long idx, ASIOSampleType t, float s) noexcept {
    const size_t stride = sample_stride(t);
    if (!buf || stride == 0 || idx < 0) return;
    auto *p = static_cast<uint8_t *>(buf) + static_cast<size_t>(idx) * stride;
    switch (t) {
        case ASIOSTInt16LSB: case ASIOSTInt16MSB:
            wr_uint(p, static_cast<uint64_t>(f_to_signed(s, 16)), 2, t == ASIOSTInt16LSB); break;
        case ASIOSTInt24LSB: case ASIOSTInt24MSB:
            wr_uint(p, static_cast<uint64_t>(f_to_signed(s, 24)), 3, t == ASIOSTInt24LSB); break;
        case ASIOSTInt32LSB: case ASIOSTInt32MSB:
            wr_uint(p, static_cast<uint64_t>(f_to_signed(s, 32)), 4, t == ASIOSTInt32LSB); break;
        case ASIOSTFloat32LSB: case ASIOSTFloat32MSB: {
            uint32_t bits; std::memcpy(&bits, &s, 4);
            wr_uint(p, bits, 4, t == ASIOSTFloat32LSB); break;
        }
        case ASIOSTFloat64LSB: case ASIOSTFloat64MSB: {
            double d = s; uint64_t bits; std::memcpy(&bits, &d, 8);
            wr_uint(p, bits, 8, t == ASIOSTFloat64LSB); break;
        }
        default: break;
    }
}

static long choose_block_size(long req, long lo, long hi, long pref, long gran) noexcept {
    if (lo <= 0 || hi < lo) return 0;
    pref = std::clamp(pref > 0 ? pref : lo, lo, hi);
    long target = std::clamp(req > 0 ? req : pref, lo, hi);
    if (gran == 0) return lo;
    if (gran > 0) {
        long lower = lo + ((target - lo) / gran) * gran;
        long upper = lower <= hi - gran ? lower + gran : lower;
        return (upper - target) < (target - lower) ? upper : lower;
    }
    long lower = lo, upper = lo;
    while (upper < target && upper <= hi / 2) { lower = upper; upper *= 2; }
    if (upper > hi) upper = lower;
    if (target <= lower) return lower;
    return (upper - target) < (target - lower) ? upper : lower;
}

/* ---- Active ASIO Engine State ---- */
struct AsioState {
    bool loaded = false;
    bool buffers_created = false;
    bool streaming = false;
    bool post_output = false;

    std::string driver_name;
    long num_inputs = 0;
    long num_outputs = 0;
    double sample_rate = 48000.0;
    long min_block = 0, max_block = 0, pref_block = 0, granularity = 0;
    long block_size = 0;
    long in_latency = 0, out_latency = 0;

    int in_ch = 1;
    int out_l_ch = 0;
    int out_r_ch = 1;

    std::vector<std::string> in_names;
    std::vector<std::string> out_names;

    ASIOBufferInfo buf_info[3] = {};
    int num_bufs = 0;
    int idx_in = -1, idx_ol = -1, idx_or = -1;
    ASIOSampleType type_in = ASIOSTInt32LSB;
    ASIOSampleType type_ol = ASIOSTInt32LSB;
    ASIOSampleType type_or = ASIOSTInt32LSB;

    std::vector<float> scratch_in;
    std::vector<float> scratch_ol;
    std::vector<float> scratch_or;

    std::atomic<os_audio_cb> cb{nullptr};
    std::atomic<void *> cb_user{nullptr};
    std::atomic<int> cb_paused{0};
    std::atomic<int> in_cb{0};

    std::atomic<float> input_gain{1.0f};
    std::atomic<int> mute{0};
    std::atomic<int> dry_bypass{0};
    std::atomic<uint64_t> callbacks{0};
    std::atomic<uint32_t> reset_requests{0};
};

static AsioState g_asio;
static thread_local bool t_rt_inited = false;

static void rt_process(long double_buf_index) noexcept {
    if (!t_rt_inited) {
        t_rt_inited = true;
        _MM_SET_FLUSH_ZERO_MODE(_MM_FLUSH_ZERO_ON);
        _MM_SET_DENORMALS_ZERO_MODE(_MM_DENORMALS_ZERO_ON);
        DWORD task_idx = 0;
        (void)AvSetMmThreadCharacteristicsW(L"Pro Audio", &task_idx);
    }

    const long n = g_asio.block_size;
    if (n <= 0 || static_cast<size_t>(n) > g_asio.scratch_in.size()) return;

    float *in_p = g_asio.scratch_in.data();
    float *ol_p = g_asio.scratch_ol.data();
    float *or_p = g_asio.scratch_or.data();

    const float gain = g_asio.input_gain.load(std::memory_order_relaxed);
    if (g_asio.idx_in >= 0) {
        void *src = g_asio.buf_info[g_asio.idx_in].buffers[double_buf_index];
        for (long i = 0; i < n; ++i) {
            in_p[i] = read_sample(src, i, g_asio.type_in) * gain;
        }
    } else {
        std::memset(in_p, 0, static_cast<size_t>(n) * sizeof(float));
    }

    if (g_asio.dry_bypass.load(std::memory_order_relaxed) != 0) {
        std::memcpy(ol_p, in_p, static_cast<size_t>(n) * sizeof(float));
        std::memcpy(or_p, in_p, static_cast<size_t>(n) * sizeof(float));
    } else if (g_asio.cb_paused.load(std::memory_order_acquire) == 0) {
        g_asio.in_cb.store(1, std::memory_order_seq_cst);
        if (g_asio.cb_paused.load(std::memory_order_seq_cst) == 0) {
            os_audio_cb fn = g_asio.cb.load(std::memory_order_acquire);
            void *user = g_asio.cb_user.load(std::memory_order_acquire);
            if (fn) {
                fn(in_p, ol_p, or_p, static_cast<int>(n), user);
            } else {
                std::memset(ol_p, 0, static_cast<size_t>(n) * sizeof(float));
                std::memset(or_p, 0, static_cast<size_t>(n) * sizeof(float));
            }
        } else {
            std::memset(ol_p, 0, static_cast<size_t>(n) * sizeof(float));
            std::memset(or_p, 0, static_cast<size_t>(n) * sizeof(float));
        }
        g_asio.in_cb.store(0, std::memory_order_release);
    } else {
        std::memset(ol_p, 0, static_cast<size_t>(n) * sizeof(float));
        std::memset(or_p, 0, static_cast<size_t>(n) * sizeof(float));
    }

    if (g_asio.mute.load(std::memory_order_relaxed) != 0) {
        std::memset(ol_p, 0, static_cast<size_t>(n) * sizeof(float));
        std::memset(or_p, 0, static_cast<size_t>(n) * sizeof(float));
    }

    if (g_asio.idx_ol >= 0) {
        void *dst = g_asio.buf_info[g_asio.idx_ol].buffers[double_buf_index];
        for (long i = 0; i < n; ++i) write_sample(dst, i, g_asio.type_ol, ol_p[i]);
    }
    if (g_asio.idx_or >= 0 && g_asio.idx_or != g_asio.idx_ol) {
        void *dst = g_asio.buf_info[g_asio.idx_or].buffers[double_buf_index];
        for (long i = 0; i < n; ++i) write_sample(dst, i, g_asio.type_or, or_p[i]);
    }

    g_asio.callbacks.fetch_add(1, std::memory_order_relaxed);
    if (g_asio.post_output) ASIOOutputReady();
}

static void asio_buffer_switch(long double_buf_index, ASIOBool /*direct_process*/) {
    rt_process(double_buf_index);
}

static ASIOTime *asio_buffer_switch_time_info(ASIOTime *params, long double_buf_index, ASIOBool /*direct_process*/) {
    rt_process(double_buf_index);
    return params;
}

static void asio_sample_rate_changed(ASIOSampleRate sRate) {
    g_asio.sample_rate = static_cast<double>(sRate);
}

static long asio_message(long selector, long value, void * /*message*/, double * /*opt*/) {
    switch (selector) {
        case kAsioSelectorSupported:
            switch (value) {
                case kAsioEngineVersion:
                case kAsioResetRequest:
                case kAsioBufferSizeChange:
                case kAsioResyncRequest:
                case kAsioLatenciesChanged:
                case kAsioSupportsTimeInfo:
                case kAsioSupportsTimeCode:
                    return 1;
                default:
                    return 0;
            }
        case kAsioEngineVersion:
            return 2;
        case kAsioResetRequest:
            g_asio.reset_requests.fetch_add(1, std::memory_order_relaxed);
            return 1;
        case kAsioBufferSizeChange:
        case kAsioResyncRequest:
        case kAsioLatenciesChanged:
            return 1;
        case kAsioSupportsTimeInfo:
            return 1;
        case kAsioSupportsTimeCode:
            return 0;
        default:
            return 0;
    }
}

static ASIOCallbacks g_callbacks = {
    asio_buffer_switch,
    asio_sample_rate_changed,
    asio_message,
    asio_buffer_switch_time_info,
};

} // namespace

extern "C" int os_asio_list_drivers(char *buf, int cap) {
    if (buf && cap > 0) buf[0] = '\0';
    (void)CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    AsioDrivers *drv = ensure_drivers();
    if (!drv) return -1;

    constexpr long kMax = 64;
    char storage[kMax][32] = {};
    char *ptrs[kMax];
    for (long i = 0; i < kMax; ++i) ptrs[i] = storage[i];
    long count = drv->getDriverNames(ptrs, kMax);

    int pos = 0;
    for (long i = 0; i < count; ++i) {
        if (i > 0 && buf && pos < cap - 1) buf[pos++] = '\n';
        for (const char *p = storage[i]; *p && buf && pos < cap - 1; ++p) buf[pos++] = *p;
    }
    if (buf && cap > 0) buf[pos < cap ? pos : cap - 1] = '\0';
    return static_cast<int>(count);
}

extern "C" void os_asio_close(void) {
    g_asio.cb_paused.store(1, std::memory_order_seq_cst);
    if (g_asio.streaming) {
        ASIOStop();
        g_asio.streaming = false;
    }
    if (g_asio.buffers_created) {
        ASIODisposeBuffers();
        g_asio.buffers_created = false;
    }
    if (g_asio.loaded) {
        ASIOExit();
        if (asioDrivers) asioDrivers->removeCurrentDriver();
        g_asio.loaded = false;
    }
    g_asio.in_names.clear();
    g_asio.out_names.clear();
    g_asio.block_size = 0;
    g_asio.num_bufs = 0;
}

extern "C" int os_asio_open(const char *driver_name, void *hwnd, int in_ch, int out_l_ch, int out_r_ch,
                            double sample_rate, long req_block, os_audio_cb cb, void *user,
                            char *err_buf, int err_cap) {
    os_asio_close();
    write_err(err_buf, err_cap, "");
    if (!driver_name || !driver_name[0]) {
        write_err(err_buf, err_cap, "no ASIO driver name provided");
        return -1;
    }

    (void)CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    (void)ensure_drivers();

    char name_buf[128] = {};
    std::strncpy(name_buf, driver_name, sizeof(name_buf) - 1);
    if (!loadAsioDriver(name_buf)) {
        char msg[200];
        std::snprintf(msg, sizeof(msg), "failed to load ASIO driver '%s'", driver_name);
        write_err(err_buf, err_cap, msg);
        return -2;
    }
    g_asio.loaded = true;
    g_asio.driver_name = driver_name;

    ASIODriverInfo info = {};
    info.asioVersion = 2;
    info.sysRef = hwnd ? hwnd : GetDesktopWindow();
    ASIOError err = ASIOInit(&info);
    if (err != ASE_OK) {
        char msg[240];
        std::snprintf(msg, sizeof(msg), "ASIOInit failed (%ld): %s", static_cast<long>(err), info.errorMessage);
        write_err(err_buf, err_cap, msg);
        os_asio_close();
        return -3;
    }

    if (ASIOGetChannels(&g_asio.num_inputs, &g_asio.num_outputs) != ASE_OK ||
        g_asio.num_inputs <= 0 || g_asio.num_outputs <= 0) {
        write_err(err_buf, err_cap, "ASIOGetChannels failed or device has 0 channels");
        os_asio_close();
        return -4;
    }

    if (sample_rate > 0.0 && ASIOCanSampleRate(sample_rate) == ASE_OK) {
        (void)ASIOSetSampleRate(sample_rate);
    }
    ASIOSampleRate actual_sr = 48000.0;
    if (ASIOGetSampleRate(&actual_sr) == ASE_OK && actual_sr > 0.0) {
        g_asio.sample_rate = static_cast<double>(actual_sr);
    } else {
        g_asio.sample_rate = sample_rate > 0.0 ? sample_rate : 48000.0;
    }

    if (ASIOGetBufferSize(&g_asio.min_block, &g_asio.max_block, &g_asio.pref_block, &g_asio.granularity) != ASE_OK) {
        write_err(err_buf, err_cap, "ASIOGetBufferSize failed");
        os_asio_close();
        return -5;
    }

    g_asio.block_size = choose_block_size(req_block, g_asio.min_block, g_asio.max_block,
                                          g_asio.pref_block, g_asio.granularity);
    if (g_asio.block_size <= 0) {
        write_err(err_buf, err_cap, "invalid ASIO buffer size");
        os_asio_close();
        return -6;
    }

    /* Enumerate all input and output channel names */
    g_asio.in_names.clear();
    g_asio.out_names.clear();
    for (long i = 0; i < g_asio.num_inputs; ++i) {
        ASIOChannelInfo ci = {};
        ci.channel = i;
        ci.isInput = ASIOTrue;
        if (ASIOGetChannelInfo(&ci) == ASE_OK && ci.name[0]) g_asio.in_names.emplace_back(ci.name);
        else g_asio.in_names.emplace_back("Input " + std::to_string(i + 1));
    }
    for (long i = 0; i < g_asio.num_outputs; ++i) {
        ASIOChannelInfo ci = {};
        ci.channel = i;
        ci.isInput = ASIOFalse;
        if (ASIOGetChannelInfo(&ci) == ASE_OK && ci.name[0]) g_asio.out_names.emplace_back(ci.name);
        else g_asio.out_names.emplace_back("Output " + std::to_string(i + 1));
    }

    /* Clamp requested channels */
    in_ch    = std::clamp(in_ch, 0, static_cast<int>(g_asio.num_inputs - 1));
    out_l_ch = std::clamp(out_l_ch, 0, static_cast<int>(g_asio.num_outputs - 1));
    out_r_ch = std::clamp(out_r_ch, 0, static_cast<int>(g_asio.num_outputs - 1));
    g_asio.in_ch = in_ch;
    g_asio.out_l_ch = out_l_ch;
    g_asio.out_r_ch = out_r_ch;

    ASIOChannelInfo ci_in = {}, ci_ol = {}, ci_or = {};
    ci_in.channel = in_ch;    ci_in.isInput = ASIOTrue;  ASIOGetChannelInfo(&ci_in);
    ci_ol.channel = out_l_ch; ci_ol.isInput = ASIOFalse; ASIOGetChannelInfo(&ci_ol);
    ci_or.channel = out_r_ch; ci_or.isInput = ASIOFalse; ASIOGetChannelInfo(&ci_or);
    g_asio.type_in = ci_in.type;
    g_asio.type_ol = ci_ol.type;
    g_asio.type_or = ci_or.type;

    if (sample_stride(g_asio.type_in) == 0 || sample_stride(g_asio.type_ol) == 0 || sample_stride(g_asio.type_or) == 0) {
        write_err(err_buf, err_cap, "unsupported ASIO sample format");
        os_asio_close();
        return -7;
    }

    std::memset(g_asio.buf_info, 0, sizeof(g_asio.buf_info));
    g_asio.num_bufs = 0;
    g_asio.idx_in = g_asio.num_bufs++;
    g_asio.buf_info[g_asio.idx_in].isInput = ASIOTrue;
    g_asio.buf_info[g_asio.idx_in].channelNum = in_ch;

    g_asio.idx_ol = g_asio.num_bufs++;
    g_asio.buf_info[g_asio.idx_ol].isInput = ASIOFalse;
    g_asio.buf_info[g_asio.idx_ol].channelNum = out_l_ch;

    if (out_r_ch != out_l_ch) {
        g_asio.idx_or = g_asio.num_bufs++;
        g_asio.buf_info[g_asio.idx_or].isInput = ASIOFalse;
        g_asio.buf_info[g_asio.idx_or].channelNum = out_r_ch;
    } else {
        g_asio.idx_or = g_asio.idx_ol;
    }

    g_asio.scratch_in.assign(static_cast<size_t>(g_asio.block_size), 0.0f);
    g_asio.scratch_ol.assign(static_cast<size_t>(g_asio.block_size), 0.0f);
    g_asio.scratch_or.assign(static_cast<size_t>(g_asio.block_size), 0.0f);

    g_asio.cb.store(cb, std::memory_order_release);
    g_asio.cb_user.store(user, std::memory_order_release);
    g_asio.cb_paused.store(0, std::memory_order_release);
    g_asio.callbacks.store(0, std::memory_order_relaxed);
    g_asio.reset_requests.store(0, std::memory_order_relaxed);

    err = ASIOCreateBuffers(g_asio.buf_info, g_asio.num_bufs, g_asio.block_size, &g_callbacks);
    if (err != ASE_OK) {
        char msg[160];
        std::snprintf(msg, sizeof(msg), "ASIOCreateBuffers failed (%ld) at block=%ld",
                      static_cast<long>(err), g_asio.block_size);
        write_err(err_buf, err_cap, msg);
        os_asio_close();
        return -8;
    }
    g_asio.buffers_created = true;

    g_asio.in_latency = 0;
    g_asio.out_latency = 0;
    (void)ASIOGetLatencies(&g_asio.in_latency, &g_asio.out_latency);
    g_asio.post_output = (ASIOOutputReady() == ASE_OK);

    err = ASIOStart();
    if (err != ASE_OK) {
        char msg[160];
        std::snprintf(msg, sizeof(msg), "ASIOStart failed (%ld)", static_cast<long>(err));
        write_err(err_buf, err_cap, msg);
        os_asio_close();
        return -9;
    }
    g_asio.streaming = true;
    return 0;
}

extern "C" void os_asio_pause_cb(int pause) {
    if (pause) {
        g_asio.cb_paused.store(1, std::memory_order_seq_cst);
        while (g_asio.in_cb.load(std::memory_order_seq_cst) != 0) {
            YieldProcessor();
        }
    } else {
        g_asio.cb_paused.store(0, std::memory_order_seq_cst);
    }
}

extern "C" void os_asio_set_cb(os_audio_cb cb, void *user) {
    g_asio.cb.store(cb, std::memory_order_release);
    g_asio.cb_user.store(user, std::memory_order_release);
}

extern "C" void os_asio_set_input_gain(float linear_gain) {
    g_asio.input_gain.store(linear_gain, std::memory_order_relaxed);
}

extern "C" void os_asio_set_mute(int mute) {
    g_asio.mute.store(mute ? 1 : 0, std::memory_order_relaxed);
}

extern "C" void os_asio_set_dry_bypass(int dry_bypass) {
    g_asio.dry_bypass.store(dry_bypass ? 1 : 0, std::memory_order_relaxed);
}

extern "C" void os_asio_control_panel(void) {
    if (g_asio.loaded) {
        (void)ASIOControlPanel();
    }
}

extern "C" void os_asio_get_status(os_asio_status *out) {
    if (!out) return;
    std::memset(out, 0, sizeof(*out));
    out->num_inputs     = static_cast<int>(g_asio.num_inputs);
    out->num_outputs    = static_cast<int>(g_asio.num_outputs);
    out->sample_rate    = g_asio.sample_rate;
    out->min_block      = g_asio.min_block;
    out->max_block      = g_asio.max_block;
    out->pref_block     = g_asio.pref_block;
    out->granularity    = g_asio.granularity;
    out->active_block   = g_asio.block_size;
    out->in_latency     = g_asio.in_latency;
    out->out_latency    = g_asio.out_latency;
    out->in_ch          = g_asio.in_ch;
    out->out_l_ch       = g_asio.out_l_ch;
    out->out_r_ch       = g_asio.out_r_ch;
    out->streaming      = g_asio.streaming ? 1 : 0;
    out->callbacks      = g_asio.callbacks.load(std::memory_order_relaxed);
    out->reset_requests = g_asio.reset_requests.load(std::memory_order_relaxed);
    std::strncpy(out->driver_name, g_asio.driver_name.c_str(), sizeof(out->driver_name) - 1);
}

extern "C" int os_asio_get_channel_name(int is_input, int ch, char *buf, int cap) {
    if (!buf || cap <= 0) return -1;
    const auto &vec = is_input ? g_asio.in_names : g_asio.out_names;
    if (ch < 0 || static_cast<size_t>(ch) >= vec.size()) {
        buf[0] = '\0';
        return -1;
    }
    std::strncpy(buf, vec[static_cast<size_t>(ch)].c_str(), static_cast<size_t>(cap - 1));
    buf[cap - 1] = '\0';
    return 0;
}

extern "C" uint32_t os_asio_reset_requests(void) {
    return g_asio.reset_requests.load(std::memory_order_relaxed);
}
