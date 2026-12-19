# Open Stomp Desktop

Native Windows desktop app running the real [Open Stomp](https://open-stomp.dev) firmware (`1.2.1`, build 161) and C/C++ DSP engine with live low-latency ASIO audio I/O (defaulting to Universal Audio Volt Input 2 -> Monitor L/R at 48 kHz).

## Features
- **Live Real-Time Audio:** Full Open Stomp signal chain (NAM A2-Lite / Fitted Filter amp, partitioned cab IR convolution, 10 OD/FX types, gate, 3 EQs, 9 mod effects, 5 delays, 5 reverbs, wah, parallel Split/Merge, global EQ, looper, tuner, and drum machine) via Steinberg ASIO.
- **Dual Parallel Amps & Cabs:** `Amp 2` and `Cab 2` blocks share the same NAM / IR slot lists as `Amp 1` and `Cab 1`, so importing or deleting a slot updates both pickers.
- **Firmware 1.2.1 UI:** Performance Home (big preset name with the chain as a strip; HOME toggles the chain view), block pages with dials, double-press a dial or slider to reset it to its default, and an enhanced Looper (arm, reverse, half speed, waveform, redo).
- **Flat Desktop Input:** `Input De-emphasis` (Settings) defaults to Off on desktop. The hardware pedal's input circuit lifts treble by about 8 dB and firmware 1.2.1 turns this filter on by default to cancel it; a flat interface input like the UA Volt Hi-Z needs no correction. Turning it on and saving still sticks across restarts.
- **All Three Hardware Models:** Hot-switch between **Dual Stomp**, **Dual Stomp Lite**, and **Tiny Stomp** without dropping your ASIO stream.
- **Native NAM & Cab IR Importer:** Drag and drop `.nam` (A2-Lite / Slimmable) or `.wav` cab IR files directly onto the pedal window, or manage all 100 NAM + 100 IR slots from the **NAM / IR** panel.
- **Persistent Virtual Flash:** Presets, scenes, settings, and imported NAM/IR slots are automatically saved to `%LOCALAPPDATA%\OpenStompDesktop\flash.bin`.
- **DSP Load Mode:** Toggle between realistic 600 MHz pedal DSP load simulation and uncapped desktop CPU load.

## Building
1. Build the native firmware + DSP DLL:
   ```powershell
   pwsh -NoProfile -File .\fw_dll\build_dll.ps1
   ```
2. Build and stage the Windows desktop app:
   ```powershell
   cargo build --release --bin open-stomp-desktop -j 2
   Copy-Item -Force .\build\fw_dll\openstomp_fw.dll .\target\release\openstomp_fw.dll
   ```
3. Run:
   ```powershell
   .\target\release\open-stomp-desktop.exe
   ```
