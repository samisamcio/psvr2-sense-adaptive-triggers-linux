# PSVR2 Sense Adaptive Triggers API for Linux

An open-source, zero-dependency **Rust** daemon, desktop **AppImage**, and **Modder SDK** for controlling **PlayStation VR2 Sense** adaptive triggers (`054C:0E45` Left, `054C:0E46` Right) directly over Bluetooth HID (`0x31` + CRC-32) on Linux.

```text
[ VR Game or Mod (Native Linux or Windows via Proton) ]
                         │
            UDP JSON (127.0.0.1:8766, <0.1 ms)
                         ▼
        [ PSVR2-Triggers AppImage / Daemon ]
                         │
      Bluetooth HID 0x31 @ offset 7 (flag 0x04) + CRC-32
                         ▼
      [ PSVR2 Sense Left & Right Adaptive Triggers ]
```

---

## VR Runtime Compatibility

Because this daemon talks directly to Linux `/dev/hidraw*` without exclusive locks and **never modifies IR tracking LED or haptic flags (`valid_flag1 = 0x00`)**, it is runtime-agnostic:

- **Monado / Envision / OpenComposite / xrizer** — Supported (IR constellation tracking stays untouched).
- **SteamVR on Linux (incl. Windows VR games running via Proton / Wine)** — Supported as long as your PSVR2 Sense controllers are paired over Linux Bluetooth. Mods running inside Proton/Wine can reach `127.0.0.1:8766` (UDP) and `127.0.0.1:8765` (HTTP/WS) directly with zero extra setup. *(Note: if a separate driver actively overwrites the trigger motor flag `0x04` every frame, it may reset active trigger effects.)*

---

## For Players: How to Use with a Game Mod (3 Steps)

If a VR game or mod supports this API, you only need to do the following:

### Step 1: Install the `udev` rule *(one-time setup)*
Download `99-psvr2-sense.rules` from **Releases** (or copy it from `packaging/`) so Linux allows non-root access to your Bluetooth controllers:

```bash
sudo cp 99-psvr2-sense.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
```
Disconnect and reconnect your PSVR2 Sense controllers over Bluetooth once after installing the rule.

### Step 2: Run the AppImage before starting your game
Download `PSVR2-Triggers-x86_64.AppImage` from **Releases**, mark it executable, and launch it:

```bash
chmod +x PSVR2-Triggers-x86_64.AppImage
./PSVR2-Triggers-x86_64.AppImage
```
- **Double-click / GUI mode:** opens the control panel and runs the API automatically in the background (you can minimize it while playing).
- **Headless daemon mode (no GUI required):** `./PSVR2-Triggers-x86_64.AppImage --daemon`
- **CLI mode:** `./PSVR2-Triggers-x86_64.AppImage --ctl status`

### Step 3: Install the game mod and play
Drop the mod into your game as usual (e.g. `BepInEx/plugins` or `Mods`) and launch the game. No ports or config files need to be changed — the mod automatically talks to the running AppImage.

---

## Officially Supported Game Mods

| Game | Status | Mod Loader | Effects | Folder |
| :--- | :--- | :--- | :--- | :--- |
| **SUPERHOT VR** *(Steam / Proton)* | Official | MelonLoader (IL2CPP) | Pistol break, Shotgun heavy break, Uzi/MG full-auto vibration, Crossbow tension, empty-mag release, Mindwave pulse | [`mods/SuperhotVR-PSVR2Triggers/`](mods/SuperhotVR-PSVR2Triggers/) |

### How to Install the SUPERHOT VR Mod (Linux / Proton)

1. **Install MelonLoader:** Download `MelonLoader.x64.zip` from [LavaGang/MelonLoader Releases](https://github.com/LavaGang/MelonLoader/releases) and extract it into your SUPERHOT VR folder (`~/.local/share/Steam/steamapps/common/SUPERHOT VR/`).
2. **Add portable .NET 6 Runtime (Proton requirement):** Download Microsoft's Windows x64 `dotnet-runtime-6.0.36-win-x64.zip` from [dotnet.microsoft.com](https://dotnet.microsoft.com/en-us/download/dotnet/6.0) and extract it into:
   ```text
   ~/.local/share/Steam/steamapps/common/SUPERHOT VR/MelonLoader/Dependencies/dotnet/
   ```
3. **Set Steam Launch Options:** In Steam → **SUPERHOT VR → Properties → Launch Options**, enter:
   ```text
   WINEDLLOVERRIDES="winhttp=n,b" %command%
   ```
4. **Install the mod DLL:** Download `SuperhotVR_PSVR2Triggers.dll` from [**Releases**](https://github.com/samisamcio/psvr2-sense-adaptive-triggers-linux/releases) and place it inside:
   ```text
   ~/.local/share/Steam/steamapps/common/SUPERHOT VR/Mods/SuperhotVR_PSVR2Triggers.dll
   ```
5. **Play:** Start `PSVR2-Triggers-x86_64.AppImage`, launch **SUPERHOT VR** from Steam, and enjoy adaptive triggers on every firearm!

See [`mods/SuperhotVR-PSVR2Triggers/README.md`](mods/SuperhotVR-PSVR2Triggers/README.md) for weapon details, configuration options (`UserData/MelonPreferences.cfg`), and instructions for building the mod from source.

---

## For Modders: Integrate in 1 Minute

Pick the single-file, zero-dependency SDK for your language from [`sdk/`](sdk/) (see **[docs/MODDER_GUIDE.md](docs/MODDER_GUIDE.md)** for full API docs and all 11 trigger modes):

- **C# (Unity / BepInEx / MelonLoader / Godot C# — works via Proton):** [`sdk/csharp/Psvr2TriggersClient.cs`](sdk/csharp/Psvr2TriggersClient.cs)
- **C++17 Header-Only (Unreal / OpenXR / SKSE / F4SE — Linux & Windows/Proton):** [`sdk/cpp/psvr2_triggers_client.hpp`](sdk/cpp/psvr2_triggers_client.hpp)
- **Python 3 (scripts & telemetry bridges):** [`sdk/python/psvr2_triggers.py`](sdk/python/psvr2_triggers.py)
- **Native C ABI (direct in-process without daemon):** `libpsvr2_triggers.so` + [`include/psvr2_triggers.h`](include/psvr2_triggers.h)

### Example (C# — Unity / BepInEx / MelonLoader)
```csharp
using Psvr2Triggers;

var triggers = new Psvr2TriggersClient();

// Equip a pistol in the right hand (trigger break/click):
triggers.SetWeapon(Psvr2Hand.Right, start: 2, end: 5, strength: 7);

// Draw a bow in the left hand:
triggers.SetBow(Psvr2Hand.Left, start: 1, end: 7, strength: 7, snapForce: 7);

// Release weapon:
triggers.SetOff(Psvr2Hand.Right);
```

### Example (Raw UDP JSON — `127.0.0.1:8766`)
```bash
echo '{"hand":"right","mode":"weapon","start_position":2,"end_position":6,"strength":8}' | nc -u -w1 127.0.0.1 8766
```

### Example (HTTP REST API — `http://127.0.0.1:8765`)
```bash
# Set firearm break/click on Right Sense
curl -X POST http://127.0.0.1:8765/api/v1/triggers/right \
  -H 'Content-Type: application/json' \
  -d '{"mode":"weapon","start_position":2,"end_position":6,"strength":8}'

# Apply built-in preset (pistol, shotgun, rifle_auto, bow, chainsaw, heavy_resistance, soft_wall, off)
curl -X POST http://127.0.0.1:8765/api/v1/presets/bow -d '{"hand":"left"}'

# Reset both triggers to neutral
curl -X POST http://127.0.0.1:8765/api/v1/reset

# Live hardware status, battery & MCU trigger-mode confirmation
curl http://127.0.0.1:8765/api/v1/status
```

---

## Features & Protocol Highlights

- **Hardware-Verified PSVR2 Sense Bluetooth `0x31` Layout** — 78-byte output report (`offset 7`, `valid_flag0 = 0x04`, IEEE CRC-32 seeded with `0xA2`), 64-byte Feature Report `0x05` wake-up, and live MCU mode confirmation (`input[42]`) + battery level (`input[33]`).
- **All 11 Trigger Modes** — `off`, `feedback`, `slope_feedback`, `multi_feedback`, `weapon`, `vibration`, `multi_vibration`, `bow`, `galloping`, `machine`, and `raw`.
- **Auto-Discovery** — Writes `/tmp/psvr2-triggers-api.json` on startup and serves `GET /api/v1/schema`.
- **Localhost-Only & Hardened** — Binds strictly to `127.0.0.1` with restricted CORS and zero external Rust crate dependencies.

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
