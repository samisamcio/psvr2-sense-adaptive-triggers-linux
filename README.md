# PSVR2 Sense Adaptive Triggers API for Linux

An open-source, zero-dependency **Rust** daemon, desktop **AppImage** (with built-in **Games Hub**), **Universal OpenXR API Layer**, **Zero-Mod UE4 & Unity (IL2CPP / Mono) Memory Watcher**, and **Modder SDK** for controlling **PlayStation VR2 Sense** adaptive triggers (`054C:0E45` Left, `054C:0E46` Right) directly over Bluetooth HID (`0x31` + CRC-32) on Linux.

```text
[ Native Game Mod ]   [ Zero-Mod Memory Watcher ]   [ Universal OpenXR Layer ]
 (e.g. SUPERHOT VR)   (BONEWORKS, STRIDE, Unity/UE4)   (Any OpenXR VR game)
          │                        │                            │
          └──────────────► [ PSVR2-Triggers AppImage ] ◄────────┘
                           (Games Hub + Plugin Wizard)
                                       │
                    Bluetooth HID 0x31 @ offset 7 (flag 0x04) + CRC-32
                                       ▼
                    [ PSVR2 Sense Left & Right Adaptive Triggers ]
```

---

## VR Runtime Compatibility

Because this daemon talks directly to Linux `/dev/hidraw*` without exclusive locks and **never modifies IR tracking LED or haptic flags (`valid_flag1 = 0x00`)**, it is runtime-agnostic:

- **Monado / Envision / PSVR2-DriverKit / OpenComposite / xrizer** — Supported (IR constellation tracking stays untouched).
- **SteamVR on Linux (incl. Windows VR games running via Proton / Wine)** — Supported as long as your PSVR2 Sense controllers are paired over Linux Bluetooth. Mods running inside Proton/Wine can reach `127.0.0.1:8766` (UDP) and `127.0.0.1:8765` (HTTP/WS) directly with zero extra setup. *(Note: if a separate driver actively overwrites the trigger motor flag `0x04` every frame, it may reset active trigger effects.)*

---

## Quick Start for Players

### Step 1: Install the `udev` rule *(one-time setup)*
Download `99-psvr2-sense.rules` from **Releases** (or copy it from `packaging/`) so Linux allows non-root access to your Bluetooth controllers:

```bash
sudo cp 99-psvr2-sense.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
```
Disconnect and reconnect your PSVR2 Sense controllers over Bluetooth once after installing the rule.

### Step 2: Run the AppImage
Download `PSVR2-Triggers-x86_64.AppImage` from [**Releases**](https://github.com/samisamcio/psvr2-sense-adaptive-triggers-linux/releases), mark it executable, and launch it:

```bash
chmod +x PSVR2-Triggers-x86_64.AppImage
./PSVR2-Triggers-x86_64.AppImage
```
- **GUI mode (default):** opens the control panel with the **Controls & Diagnostics** and **Games** tabs, and runs the API automatically in the background (minimize it while playing).
- **Headless daemon mode:** `./PSVR2-Triggers-x86_64.AppImage --daemon`
- **CLI mode:** `./PSVR2-Triggers-x86_64.AppImage --ctl status`
- **Standalone UE4/Unity inspector & plugin runner:** `./PSVR2-Triggers-x86_64.AppImage --memwatch --help`

### Step 3: Open the **Games** tab in the AppImage
Switch to the **Games** tab to:
- Click **Refresh Plugins from GitHub** to pull the latest official & community JSON plugins from [`plugins/catalog.json`](plugins/catalog.json) without updating the AppImage!
- Click **Grant Memory Read Permission (One-Click)** (native desktop password prompt via `pkexec`) to enable zero-mod **Unreal Engine 4** and **Unity (IL2CPP & Mono)** memory plugins like **BONEWORKS**, **STRIDE VR**, and **STRIDE: Fates**.
- Click **Auto-Install Mod (One-Click)** on native mod plugins like **SUPERHOT VR** (auto-detects your Steam library, installs MelonLoader + portable `.NET 6` + the mod `.dll` automatically!).
- Click **Edit Plugin** on any memory plugin to customize trigger modes/strengths with 13+ presets & live sliders (**Test Feel (Right)**) or record new weapons in VR with a 5-second countdown + instant hot-reload!
- Use the built-in **Universal Plugin Creator Wizard (UE4 + Unity)** (pick `.exe` → auto-detect UE4 / Unity IL2CPP / Unity Mono → 3 live snapshots with 5s VR countdown → auto Memory Diff → **Save Locally** or **Publish to GitHub** in one click!) to add new VR games with zero coding!
- Toggle **Universal OpenXR Smart Mode** for any other OpenXR VR game.

Want to add a new VR game? Anyone can contribute a JSON plugin via Pull Request (or directly from the AppImage **Publish to GitHub** button) — see **[docs/PLUGIN_GUIDE.md](docs/PLUGIN_GUIDE.md)**!

---

## Officially Supported Games & Modes

| Game / Mode | Engine & Type | Game Mods Needed? | Anti-Cheat Safe? | Trigger & Dynamic Recoil Effects |
| :--- | :--- | :---: | :---: | :--- |
| **Blade & Sorcery** *(Steam / Proton)* | **Official — Unity Mono Plugin** ([`plugins/blade_and_sorcery.json`](plugins/blade_and_sorcery.json)) | **None** | Singleplayer only (read-only RAM) | Dynamic **Bowstring** draw tension (`0x22`) + arrow release snap recoil; **Fire / Lightning / Gravity / Merge** spell triggers & cast recoil; weight-scaled **Melee** triggers (Dagger / 1H / 2H / Shield) + stab/slash/parry impact haptics |
| **BONEWORKS** *(Steam / Proton)* | **Official — Unity 2018.4 IL2CPP Plugin** ([`plugins/boneworks.json`](plugins/boneworks.json)) | **None** | Singleplayer only (read-only RAM) | Automatically classifies **every** firearm (Pistols, Heavy Semi-Auto, Assault Rifles 600 RPM, Fast SMGs 750+ RPM) + **dynamic per-shot recoil kick**; Empty / Unchambered = Off; Crates/Melee/Foregrips = Off |
| **STRIDE VR** *(Steam / Proton)* | **Official — UE 4.27 Plugin** ([`plugins/stride_vr.json`](plugins/stride_vr.json)) | **None** | Singleplayer only (read-only RAM) | Per-hand Pistol (crisp click), Shotgun (heavy stiff break), UZI/SMG (35 Hz full-auto vibration) + **dynamic per-shot recoil kick**, Empty Mag = Off, Parkour/Empty Hand = Off |
| **STRIDE: Fates** *(Steam / Proton)* | **Official — UE 4.27 Plugin** ([`plugins/stride_fates.json`](plugins/stride_fates.json)) | **None** | Singleplayer only (read-only RAM) | Per-hand Pistol, Shotgun, SMG/UZI + **dynamic per-shot recoil kick**, Empty Mag = Off, Non-firearm items & enemies = Off |
| **SUPERHOT VR** *(Steam / Proton)* | **Official — Auto-Install MelonLoader Mod** ([`plugins/superhot_vr.json`](plugins/superhot_vr.json), [`mods/SuperhotVR-PSVR2Triggers/`](mods/SuperhotVR-PSVR2Triggers/)) | One-Click Auto-Install (`SuperhotVR_PSVR2Triggers.dll`) | Singleplayer | Per-hand Pistol, Shotgun, Uzi/MG vibration, Crossbow bowstring, Bazooka, Empty Mag = Off, Mindwave pulse, Non-firearm items = Off |
| **Any OpenXR VR Game** | **Experimental — Universal OpenXR Smart Mode** *(AppImage `Games` tab)* | **None** | **Yes (100%)** | Official Khronos OpenXR API layer (`smart`, `haptic_only`, or `always_weapon`) translating trigger/grip/haptics into adaptive triggers |

---

### 1. Zero-Mod Plugins — BONEWORKS, STRIDE VR, STRIDE: Fates *(UE4 & Unity IL2CPP / Mono)*

The AppImage includes a built-in read-only **Unreal Engine 4** and **Unity (IL2CPP & Mono)** Memory Watcher (`process_vm_readv`) driven by lightweight JSON plugins in [`plugins/`](plugins/) — **no files in the game folder and no DLL injection**.

1. Open **`PSVR2-Triggers-x86_64.AppImage`** → **Games** tab.
2. Click **Grant Memory Read Permission (One-Click)** in the top bar (enters your system password once via `pkexec` to set `kernel.yama.ptrace_scope = 0` persistently across reboots — no terminal needed!).
   *(Manual terminal alternative: `echo 'kernel.yama.ptrace_scope = 0' | sudo tee /etc/sysctl.d/10-ptrace-psvr2.conf && sudo sysctl --system`)*
3. Click **Refresh Plugins from GitHub** to ensure you have the latest plugin definitions.
4. Click **Enable** on **BONEWORKS**, **STRIDE VR**, or **STRIDE: Fates**, then launch the game from Steam!
   - The watcher attaches automatically, displays live Left/Right weapon status in the Games tab, and resets both triggers to neutral when you exit.
   - In **BONEWORKS**, make sure a round is chambered (rack the slide after inserting a magazine) — an unchambered/empty gun intentionally releases trigger tension (`Off`) until racked!
   - Want to tweak trigger feel or add a new weapon? Click **Edit Plugin** on any card, adjust presets/sliders (click **Test Feel (Right)** to feel it live), and click **Save Changes (Hot-Reload)**.

---

### 2. Universal OpenXR Smart Mode — Any OpenXR Game *(Toggle in AppImage → `Games`)*

Uses a bundled Khronos **OpenXR implicit API Layer** ([`openxr-layer/`](openxr-layer/)) that sits cleanly between your VR game and Monado / Envision / SteamVR — **zero mods, zero memory reading, 100% Anti-Cheat safe**.

1. Open **`PSVR2-Triggers-x86_64.AppImage`** → **Games** tab → choose a mode (`Smart`, `Haptic Only`, or `Always Weapon`) → click **Enable OpenXR Smart Mode**.
2. Launch (or restart) any OpenXR VR game.
3. **Notes:**
   - Because OpenXR does not expose weapon class names, *Smart* mode uses trigger + grip + haptic heuristics — strong non-weapon haptics (e.g. parkour ledges) may briefly arm a trigger.
   - Automatically skips `SUPERHOT VR` and `StrideClient` via `~/.config/psvr2-triggers/openxr-layer.conf` so it never clashes with dedicated game integrations.
   - To disable for a single Steam game, add to Launch Options: `DISABLE_PSVR2_TRIGGERS_LAYER=1 %command%`

---

### 3. SUPERHOT VR — One-Click Auto-Install Native Mod (MelonLoader IL2CPP)

**Easiest way (One-Click in AppImage):**
1. Open **`PSVR2-Triggers-x86_64.AppImage`** → **Games** tab → on the **SUPERHOT VR** card click **Auto-Install Mod (One-Click)**.
   - It automatically locates your Steam library, installs **MelonLoader**, downloads the portable Windows x64 **.NET 6 Runtime** (required under Proton), and installs **`SuperhotVR_PSVR2Triggers.dll`**.
2. In Steam → **SUPERHOT VR → Properties → Launch Options**, paste:
   ```text
   WINEDLLOVERRIDES="winhttp=n,b" %command%
   ```
3. Keep the AppImage open and launch **SUPERHOT VR** from Steam!

*(For manual installation, custom trigger settings in `UserData/MelonPreferences.cfg`, or building from source, see [`mods/SuperhotVR-PSVR2Triggers/README.md`](mods/SuperhotVR-PSVR2Triggers/README.md).)*

---

### 4. Create & Share Plugins for New Games (Universal Wizard — Zero Code)

Want to add adaptive triggers to another singleplayer **UE4** or **Unity (IL2CPP / Mono)** VR game?
1. Open **`PSVR2-Triggers-x86_64.AppImage`** → **Games** tab → **Universal Plugin Creator Wizard (UE4 + Unity)**.
2. Click **Scan Steam UE4 & Unity Games**, pick your game, and click **Step 1: Detect Engine & Scan .exe**.
3. Launch the game in VR, enter a map, and take 3 snapshots with the built-in 5-second VR audio countdown:
   - **1. Empty Hands** → drop all weapons during the timer.
   - **2. Holding Weapon** → hold a gun in your **Right hand** during the timer.
   - **3. After 1 Shot** → fire 1 bullet **during** the timer so ammo drops before capture.
   - *(Optional)* Add extra weapon variants using 13+ presets or custom sliders (**Test Feel (Right)**).
4. Click **Done — Save & Enable Locally** to test immediately, or **Publish to GitHub (Share with Everyone)** to open a pre-filled Pull Request page so every user gets your plugin via **Refresh Plugins from GitHub**!

Full JSON schema & CLI tools (`--memwatch scan-exe`, `inspect-ue4`, `inspect-unity`, `watch-plugin`) are documented in **[docs/PLUGIN_GUIDE.md](docs/PLUGIN_GUIDE.md)**.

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

# Fire a timed dynamic recoil / haptic pulse on Right Sense (Monado-safe, leaves trigger + IR LEDs untouched)
curl -X POST http://127.0.0.1:8765/api/v1/haptics/right \
  -H 'Content-Type: application/json' \
  -d '{"intensity":235,"duration_ms":90}'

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

Requires Rust (`cargo`), `gcc`, `pkg-config`, `gtk3`, `webkit2gtk-4.1`, and `openxr` headers (optional, for bundling the OpenXR API layer):

```bash
cargo test
./packaging/build-appimage.sh
```

## License

MIT — see [LICENSE](LICENSE).

## Disclaimer

This is an independent open-source project created for hardware interoperability on Linux and is **not affiliated with, endorsed by, or sponsored by Sony Interactive Entertainment Inc.** "PlayStation", "PS VR2", and "PlayStation VR2 Sense" are registered trademarks or trademarks of Sony Interactive Entertainment Inc. No proprietary Sony firmware, keys, or binaries are distributed in this repository.
