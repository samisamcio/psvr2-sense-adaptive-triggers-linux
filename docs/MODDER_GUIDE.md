# Modder & Game Integration Guide — PSVR2 Sense Adaptive Triggers API

This API lets **any VR game or mod**—both native Linux titles and **Windows VR games running under Proton / Wine**—drive the PlayStation VR2 Sense adaptive triggers without touching raw HID or interfering with **Monado / Envision** optical tracking.

---

## 1. Architecture Overview

1. The player launches **PSVR2-Triggers** (AppImage or `psvr2-triggersd`).
2. The daemon opens the Bluetooth `/dev/hidraw*` nodes for Left (`054C:0E45`) and Right (`054C:0E46`) Sense controllers in non-exclusive Monado-safe mode.
3. Three local endpoints are exposed on `127.0.0.1`:
   - **Realtime UDP JSON (`127.0.0.1:8766`)** — **Recommended for VR mods.** `<0.1 ms` fire-and-forget latency; never stalls a 90/120 Hz render loop. Works seamlessly from Windows mods running under Proton/Wine (`127.0.0.1` maps directly to Linux localhost).
   - **HTTP REST API (`http://127.0.0.1:8765/api/v1/...`)** — Status, live MCU confirmation, battery level, schema (`GET /api/v1/schema`), and trigger updates.
   - **WebSocket (`ws://127.0.0.1:8765/ws`)** — Bidirectional live status stream for overlays and UI tools.
   - **Native C ABI (`libpsvr2_triggers.so` + `include/psvr2_triggers.h`)** — Direct in-process hidraw control for C/C++/OpenXR engines.
4. On startup the daemon writes `/tmp/psvr2-triggers-api.json` for automatic discovery:
   ```json
   {
     "api": "psvr2-sense-adaptive-triggers",
     "version": 1,
     "pid": 12345,
     "http": "http://127.0.0.1:8765",
     "ws": "ws://127.0.0.1:8765/ws",
     "udp": "127.0.0.1:8766"
   }
   ```

---

## 2. Drop-In Single-File SDKs

### C# (Unity / BepInEx / MelonLoader / Godot C#)
Copy **`sdk/csharp/Psvr2TriggersClient.cs`** directly into your mod project (zero external dependencies, built-in per-hand deduplication so calling inside `Update()` is safe):

```csharp
using Psvr2Triggers;

public class MyVrWeaponMod
{
    private readonly Psvr2TriggersClient _triggers = new Psvr2TriggersClient();

    public void OnEquipPistol(bool rightHand)
    {
        var hand = rightHand ? Psvr2Hand.Right : Psvr2Hand.Left;
        _triggers.SetWeapon(hand, start: 2, end: 5, strength: 6);
    }

    public void OnEquipFullAuto(bool rightHand)
    {
        var hand = rightHand ? Psvr2Hand.Right : Psvr2Hand.Left;
        _triggers.SetVibration(hand, position: 2, amplitude: 7, frequencyHz: 28);
    }

    public void OnReleaseWeapon(bool rightHand)
    {
        _triggers.SetOff(rightHand ? Psvr2Hand.Right : Psvr2Hand.Left);
    }
}
```

### C++17 (Header-Only — Unreal / OpenXR / SKSE / F4SE / Windows+Linux)
Include **`sdk/cpp/psvr2_triggers_client.hpp`**:

```cpp
#include "psvr2_triggers_client.hpp"

psvr2::TriggersClient triggers;
triggers.set_weapon(psvr2::Hand::Right, 2, 6, 8);
triggers.set_bow(psvr2::Hand::Left, 1, 7, 7, 7);
triggers.reset();
```

### Python 3 (Telemetry Bridges & Scripts)
Use **`sdk/python/psvr2_triggers.py`**:

```python
from psvr2_triggers import Psvr2TriggersClient

client = Psvr2TriggersClient()
client.weapon("right", start_position=2, end_position=6, strength=8)
client.bow("left", start_position=1, end_position=7, strength=7, snap_force=7)
```

---

## 3. JSON Protocol Reference

Send to UDP `127.0.0.1:8766` (include `"hand": "left" | "right" | "both"`) or `POST http://127.0.0.1:8765/api/v1/triggers/{left|right|both}`.

| Mode (`mode`) | Parameters | Typical VR Use |
| :--- | :--- | :--- |
| `off` | *(none)* | Empty hand / reset |
| `feedback` | `position` (0..9), `strength` (0..8) | Heavy grip, solid resistance wall |
| `slope_feedback` | `start_position` (0..8), `end_position` (1..9), `start_strength` (1..8), `end_strength` (1..8) | Progressive tension / squeeze |
| `multi_feedback` | `strengths`: array of 10 ints `0..8` | Custom 10-zone resistance curve |
| `weapon` | `start_position` (2..7), `end_position` (3..8), `strength` (1..8) | Pistol / shotgun trigger break |
| `vibration` | `position` (0..9), `amplitude` (1..8), `frequency` (1..255 Hz) | Automatic rifle recoil / rumble |
| `multi_vibration` | `frequency` (1..255), `amplitudes`: array of 10 ints `0..8` | Zoned vibration |
| `bow` | `start_position` (0..7), `end_position` (1..8), `strength` (1..8), `snap_force` (1..8) | Bowstring draw & snap-back |
| `galloping` | `start_position` (0..8), `end_position` (1..9), `first_foot` (0..6), `second_foot` (1..7), `frequency` (1..255) | Dual-pulse mechanical rhythm |
| `machine` | `start_position` (1..8), `end_position` (2..9), `amplitude_a` (0..7), `amplitude_b` (0..7), `frequency` (1..255), `period` (0..255) | Chainsaw / drill / machinery |
| `raw` | `bytes`: array of 11 bytes `0..255` | Direct raw Sony opcode payload |

Quick presets via UDP: `{"hand":"right","preset":"pistol"}` (`off`, `pistol`, `shotgun`, `rifle_auto`, `bow`, `chainsaw`, `heavy_resistance`, `soft_wall`).
Reset both via UDP: `{"action":"reset"}`.
