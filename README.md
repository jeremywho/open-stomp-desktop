# Open Stomp Desktop

Native Windows desktop app running the real [Open Stomp](https://open-stomp.dev) firmware (`1.2.1`, build `161`, from [JackMechem/open-stomp-firmware](https://github.com/JackMechem/open-stomp-firmware)) and C/C++ DSP engine with live low-latency Steinberg ASIO audio I/O and a Vulkan (`wgpu`) UI.

## Features
- **Live Real-Time Audio:** Full Open Stomp signal chain (NAM A2-Lite / Fitted Filter amp, partitioned cab IR convolution, 10 OD/FX types, gate, 3 EQs, 9 mod effects, 5 delays, 5 reverbs, wah, parallel Split/Merge, global EQ, looper, tuner, and drum machine) via Steinberg ASIO. Works with any Windows ASIO interface (auto-selects the first available driver if none is configured; tested at 48 kHz / 32 samples / 5.7 ms round-trip on Universal Audio Volt).
- **Dual Parallel Amps & Cabs:** `Amp 2` and `Cab 2` blocks share the same NAM / IR slot lists as `Amp 1` and `Cab 1`, so importing or deleting a slot updates both pickers.
- **Firmware 1.2.1 UI:** Performance Home (big preset name with the chain strip; `HOME` toggles the full chain view), block pages with dials, double-press a dial or slider to reset it to its default, and an enhanced Looper (arm, reverse, half speed, waveform, redo).
- **Flat Desktop Input:** `Input De-emphasis` (Settings) defaults to Off on desktop. The hardware pedal's analog input circuit lifts treble by about 8 dB and firmware 1.2.1 turns this filter on by default to cancel it; a flat Hi-Z audio interface input needs no correction. Turning it on and saving still persists across restarts.
- **All Three Hardware Models:** Hot-switch between **Dual Stomp**, **Dual Stomp Lite**, and **Tiny Stomp** without dropping your ASIO stream.
- **Native NAM & Cab IR Importer:** Drag and drop `.nam` (A2-Lite / Slimmable) or `.wav` cab IR files directly onto the pedal window, or manage all 100 NAM + 100 IR slots from the **NAM / IR** panel.
- **Persistent Virtual Flash:** Presets, scenes, settings, and imported NAM/IR slots are automatically saved to `%LOCALAPPDATA%\OpenStompDesktop\flash.bin`.
- **Vulkan Presentation & Low Idle Load:** Uses `eframe`/`wgpu` pinned to Vulkan with `PresentMode::Fifo`, pixel-dirty LCD texture uploads, and adaptive repaint throttling.
- **DSP Load Mode:** Toggle between realistic 600 MHz pedal DSP load simulation and uncapped desktop CPU load.

## Controls
Like the real Open Stomp hardware, the 320×240 LCD is non-touch — navigate with the **EDIT** knob and chassis buttons (mouse or keyboard):
- **EDIT knob:** Click to press, drag/mouse-wheel to turn, hold (`>= 350 ms`) to hold (`←` / `→` to turn, `Enter` to press)
- **Chassis buttons:** `Q` = G-EQ, `W` = SYS, `E` = SAVE, `R` / `Esc` = HOME
- **Module shortcuts:** `1`–`8` (Gate, OD/FX, Amp, Cab, EQ, Mod, Delay, Reverb)
- **Footswitches & chords:** `Z` / `X` (Left / Right footswitch), `C` (Press Both / Tuner), `L` (Looper), `D` (Drums), `T` (Toe Switch), `↑` / `↓` (Expression pedal), `-` / `=` (Master volume)

## Prerequisites
Two upstream dependencies live under `third_party/` (gitignored):
1. **Open Stomp Firmware (`v1.2.1`, build 161):**
   ```powershell
   git clone https://github.com/JackMechem/open-stomp-firmware.git third_party/open-stomp-firmware
   git -C third_party/open-stomp-firmware checkout a9fc305
   ```
2. **Steinberg ASIO SDK:** Download the ASIO SDK directly from [Steinberg Developers](https://www.steinberg.net/developers/) (not redistributed here per Steinberg's license) and unpack it so `third_party/asiosdk/common/asio.cpp` exists.
3. **Toolchain & Runtime:**
   - Windows 10/11 x64 with a Vulkan-capable GPU
   - Rust (stable MSVC toolchain)
   - Visual Studio (or Build Tools) with **Desktop development with C++**
   - Clang (`winget install LLVM.LLVM` or Visual Studio's C++ Clang tools; or pass `-Clang <path>`)

## Building
1. Build the native firmware + DSP DLL:
   ```powershell
   pwsh -NoProfile -File .\fw_dll\build_dll.ps1
   ```
2. Build and stage the Windows desktop app:
   ```powershell
   cargo build --release --bin open-stomp-desktop
   Copy-Item -Force .\build\fw_dll\openstomp_fw.dll .\target\release\openstomp_fw.dll
   New-Item -ItemType Directory -Force .\target\release\assets | Out-Null
   Copy-Item -Force .\assets\demo-flash.bin .\target\release\assets\demo-flash.bin
   ```
3. Run:
   ```powershell
   .\target\release\open-stomp-desktop.exe
   ```

## License
Licensed under the **GNU General Public License v3.0** ([LICENSE](LICENSE)), matching upstream [open-stomp-firmware](https://github.com/JackMechem/open-stomp-firmware). Steinberg's ASIO SDK is proprietary and is not included in this repository; users building from source must obtain it directly from Steinberg under Steinberg's ASIO SDK License Agreement.
