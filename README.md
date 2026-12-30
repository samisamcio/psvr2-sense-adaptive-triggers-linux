# PSVR2 Sense Adaptive Triggers API for Linux

An open-source, zero-dependency **Rust** daemon, desktop **AppImage**, and **Modder SDK** for controlling **PlayStation VR2 Sense** adaptive triggers (`054C:0E45` Left, `054C:0E46` Right) directly over Bluetooth HID (`0x31` + CRC-32) on Linux.

Designed to coexist safely with **Monado / Envision** — only adaptive trigger actuator bits are modified; IR tracking LEDs and haptics are untouched.

## Features

- **Hardware-Verified PSVR2 Sense Bluetooth `0x31` Protocol** — 78-byte output report (`offset 7`, `valid_flag0 = 0x04`, IEEE CRC-32 seeded with `0xA2`), 64-byte Feature Report `0x05` handshake, and live MCU trigger-mode confirmation (`input[42]`) + battery level (`input[33]`).
- **All 11 Trigger Modes** — `Off (0x05)`, `Feedback (0x21)`, `SlopeFeedback`, `MultiplePositionFeedback`, `Weapon (0x25)`, `Vibration (0x26)`, `MultiplePositionVibration`, `Bow (0x22)`, `Galloping (0x23)`, `Machine (0x27)`, and `Raw (11 bytes)`.
- **Desktop AppImage (`1.6 MB`)** — Native GTK3 + WebKit2GTK control panel that automatically runs the background API daemon.
- **Modder-Friendly Local APIs** — Works from both native Linux games and **Windows VR games running via Proton / Wine**:
  - **Realtime UDP JSON** (`127.0.0.1:8766`) — `<0.1 ms` fire-and-forget for 90/120 Hz VR game loops.
  - **REST API** (`http://127.0.0.1:8765/api/v1/...`) & **WebSocket** (`ws://127.0.0.1:8765/ws`).
  - **C ABI Shared Library** (`libpsvr2_triggers.so` + `include/psvr2_triggers.h`).
- **Drop-In Single-File SDKs** — Zero-dependency clients for **C#** (Unity / BepInEx / MelonLoader), **C++17** (Unreal / OpenXR / Windows+Linux), and **Python 3**.

---

## Quick Start (Linux / Arch / CachyOS)

### 1. Install the `udev` rule (once)
Allows non-root access to the Bluetooth `/dev/hidraw*` devices of your PSVR2 Sense controllers:

```bash
sudo cp packaging/99-psvr2-sense.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
```
Reconnect your PSVR2 Sense controllers via Bluetooth after installing the rule.

### 2. Run the AppImage
Download `PSVR2-Triggers-x86_64.AppImage` from **Releases** (or build it yourself with `./packaging/build-appimage.sh`):

```bash
chmod +x PSVR2-Triggers-x86_64.AppImage
./PSVR2-Triggers-x86_64.AppImage
```

Other modes:
```bash
./PSVR2-Triggers-x86_64.AppImage --daemon       # Headless API daemon only
./PSVR2-Triggers-x86_64.AppImage --ctl status   # Built-in CLI client
```

---

## Using the API in Games & Mods

See **[docs/MODDER_GUIDE.md](docs/MODDER_GUIDE.md)** for full integration guides (Unity/BepInEx, Unreal/C++, Python, Proton, and full JSON schema).

### Realtime UDP (fastest, recommended for VR mods — `127.0.0.1:8766`)
```json
{"hand":"right","mode":"weapon","start_position":2,"end_position":6,"strength":8}
```

### REST API (`http://127.0.0.1:8765`)
```bash
# Set firearm break/click on Right Sense
curl -X POST http://127.0.0.1:8765/api/v1/triggers/right \
  -H 'Content-Type: application/json' \
  -d '{"mode":"weapon","start_position":2,"end_position":6,"strength":8}'

# Apply built-in preset
curl -X POST http://127.0.0.1:8765/api/v1/presets/bow -d '{"hand":"left"}'

# Reset both triggers to neutral
curl -X POST http://127.0.0.1:8765/api/v1/reset

# Live hardware status & MCU confirmation
curl http://127.0.0.1:8765/api/v1/status
```

### C# (Unity / BepInEx / MelonLoader — works through Proton!)
Copy `sdk/csharp/Psvr2TriggersClient.cs` into your mod:
```csharp
using var triggers = new Psvr2Triggers.Psvr2TriggersClient();
triggers.SetWeapon(Psvr2Triggers.Psvr2Hand.Right, start: 2, end: 6, strength: 8);
```

---

## Building from Source

Requires Rust (`cargo`), `gcc`, `pkg-config`, `gtk3`, and `webkit2gtk-4.1`:

```bash
cargo test
./packaging/build-appimage.sh
```

## License

MIT — see [LICENSE](LICENSE).

## Disclaimer

This is an independent open-source project created for hardware interoperability on Linux and is **not affiliated with, endorsed by, or sponsored by Sony Interactive Entertainment Inc.** "PlayStation", "PS VR2", and "PlayStation VR2 Sense" are registered trademarks or trademarks of Sony Interactive Entertainment Inc. No proprietary Sony firmware, keys, or binaries are distributed in this repository.
