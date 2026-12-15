/* Native Windows host override of firmware/include/rt.h for open-stomp-desktop.
 * Identical to upstream rt.h under OS_SIM, except irq_off/on/save/restore map to
 * a reentrant spinlock so the firmware main thread and the real-time ASIO audio
 * thread safely share main.c's interrupt-protected globals. */
#pragma once
#include <stdint.h>

#ifdef OS_SIM
volatile uint32_t *sim_reg(uint32_t a);
const volatile char *sim_xip(uint32_t a);
void sim_irq_off(void);
void sim_irq_on(void);
uint32_t sim_irq_save(void);
void sim_irq_restore(uint32_t pm);
#define REG32(a) (*sim_reg((uint32_t)(a)))
#define FLASH_XIP(a) sim_xip((uint32_t)(a))
static inline void irq_off(void) { sim_irq_off(); }
static inline void irq_on(void) { sim_irq_on(); }
static inline void irq_start(void) {}
static inline uint32_t irq_save(void) { return sim_irq_save(); }
static inline void irq_restore(uint32_t pm) { sim_irq_restore(pm); }
#else
#error "native_inc/rt.h must be compiled with -DOS_SIM"
#endif

#define GPIO1_BASE 0x401B8000u
#define GPIO2_BASE 0x401BC000u
#define GPIO3_BASE 0x401C0000u
#define GPIO_DR(b)       REG32((b) + 0x00)
#define GPIO_DR_SET(b)   REG32((b) + 0x84)
#define GPIO_DR_CLEAR(b) REG32((b) + 0x88)

#define SCB_VTOR   REG32(0xE000ED08u)
#define DBG_DEMCR  REG32(0xE000EDFCu)
#define DWT_CTRL   REG32(0xE0001000u)
#define DWT_CYCCNT REG32(0xE0001004u)

#define FS_LEFT_PORT   GPIO1_BASE
#define FS_LEFT_BIT    20u
#define FS_RIGHT_PORT  GPIO1_BASE
#define FS_RIGHT_BIT   19u
#define KEY_SYS_PORT   GPIO3_BASE
#define KEY_SYS_BIT    26u
#define LED_LEFT_PORT  GPIO2_BASE
#define LED_LEFT_BIT   4u
#define LED_RIGHT_PORT GPIO2_BASE
#define LED_RIGHT_BIT  11u

static inline int pin_low(uint32_t port, uint32_t bit) { return !(GPIO_DR(port) & (1u << bit)); }
static inline void led(uint32_t port, uint32_t bit, int on)
{
    if (on) GPIO_DR_SET(port) = 1u << bit;
    else    GPIO_DR_CLEAR(port) = 1u << bit;
}

#define FLASH_MAPPED_END 0x60400000u

#define CYCLES_PER_MS 600000u
static inline void delay_ms(uint32_t ms)
{
    DBG_DEMCR |= 1u << 24;
    DWT_CTRL |= 1u;
    uint32_t start = DWT_CYCCNT;
    while ((uint32_t)(DWT_CYCCNT - start) < ms * CYCLES_PER_MS) { }
}

static inline uint32_t core_hz(void)
{
    uint32_t div = REG32(0x400D8000u) & 0x7Fu;
    uint32_t arm_podf = (REG32(0x400FC010u) & 7u) + 1u;
    uint32_t ahb_podf = ((REG32(0x400FC014u) >> 10) & 7u) + 1u;
    return (uint32_t)(12000000ull * div / arm_podf / ahb_podf);
}

#define APP_MAGIC 0x5746534Fu
#define VEC_MAGIC 7
#define VEC_SIZE  8
#define VEC_CRC   9
#define VEC_VERSION 10
#define VEC_BUILD   13
#if defined(FW_VER_MAJOR)
#define FW_VER_PACKED ((uint32_t)(FW_VER_MAJOR) << 16 | (uint32_t)(FW_VER_MINOR) << 8 | (uint32_t)(FW_VER_PATCH))
#else
#define FW_VER_PACKED 0u
#define FW_BUILD      0u
#endif

static inline uint32_t rd32le(const uint8_t *p)
{
    return (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
}

static inline void wr32le(uint8_t *p, uint32_t v)
{
    p[0] = (uint8_t)v; p[1] = (uint8_t)(v >> 8); p[2] = (uint8_t)(v >> 16); p[3] = (uint8_t)(v >> 24);
}

#define CRC_NO_SKIP 0xFFFFFFFFu
static inline uint32_t crc32_image(const volatile uint8_t *p, uint32_t len, uint32_t skip)
{
    uint32_t c = 0xFFFFFFFFu;
    for (uint32_t i = 0; i < len; i++) {
        uint8_t b = (skip != CRC_NO_SKIP && i >= skip && i < skip + 4u) ? 0 : p[i];
        c ^= b;
        for (int k = 0; k < 8; k++) c = (c >> 1) ^ (0xEDB88320u & -(c & 1u));
    }
    return ~c;
}
