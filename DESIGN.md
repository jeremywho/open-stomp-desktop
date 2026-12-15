# Open Stomp Desktop — Visual & UX Design

## Visual Character
Domain reference: dark anodized guitar multi-effects pedal on a quiet studio desk (inspired by SORAN Dual Stomp / Line 6 HX Stomp hardware). Functional, tactile, high-contrast instrument chrome with zero decorative SaaS fluff.

## Palette
- Workbench backdrop: `#111317`
- Pedal chassis fill: `#1D2026` (bevel `#333944`, pressed cap `#15181D`)
- Recessed LCD bezel & control wells: `#0B0D10`
- Primary text: `#ECEFF4` (WCAG AA+ on `#1D2026` and `#111317`)
- Secondary/muted text: `#9AA3B2` (WCAG AA >= 4.5:1 on `#1D2026` and `#111317`)
- Active hardware accent: `#D99B26` (warm instrument amber for active selections/toggles)
- Hardware LED exception: footswitch halos and module status LEDs render the exact firmware-driven PWM colors (cyan-blue `#4696FF`, amber `#FFC41E`, active module LED) because they are faithful telemetry outputs of the running firmware's GPIO pins.

## Typography
- Native Windows `Segoe UI` (`segoeui.ttf`) for all UI chrome, with tabular figures for meters, sample rate, latency, and DSP percentages.
- LCD screen rendered pixel-exact (`TextureOptions::NEAREST`) at integer/clean scale from the firmware's 320x240 RGB565 framebuffer.

## Surface & Radius Grammar
- Concentric corners: chassis `14 px`, recessed screen bezel `8 px`, tactile buttons `5 px`, toolbar controls `6 px`.
- Flat tonal surfaces separated by crisp 1 px machined borders — no gradients on buttons, no glassmorphism, no emoji, no animated badges.
