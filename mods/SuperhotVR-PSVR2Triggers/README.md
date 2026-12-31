# SUPERHOT VR — PSVR2 Sense Adaptive Triggers Mod (Official)

Official **MelonLoader (IL2CPP)** mod adding native **PlayStation VR2 Sense adaptive trigger** feedback to **SUPERHOT VR** (Steam Unity `2022.3` IL2CPP build) via the Linux `PSVR2-Triggers` API (`udp://127.0.0.1:8766`).

## Trigger Effects

| Held Item / Action | Trigger Effect |
| :--- | :--- |
| **Pistol (`PistolGun`)** | Crisp semi-auto firearm click/break (`Weapon 0x25`) |
| **Shotgun (`ShotGun`)** | Heavy stiff trigger pull + hard break (`Weapon 0x25`) |
| **Uzi / Machine Gun (`UziGun` / `MachineGun`)** | Rapid full-auto trigger vibration (`Vibration 0x26`) |
| **Crossbow (`CrossbowGun`)** | Bowstring pull tension + snap-back (`Bow 0x22`) |
| **Bazooka (`BazookaGun`)** | Heavy launcher resistance + break (`Weapon 0x25`) |
| **Empty Magazine (`ammoCount == 0`)** | Instant neutral release (`Off 0x05`) so you immediately feel when the gun is dry |
| **Non-Firearm / Melee / Throwable Items** | Neutral (`Off 0x05`) — no unwanted resistance when grabbing objects |
| **Mindwave (`MindDeathWaveSystem`)** | Dual-hand oscillating pulse (`Machine 0x27`) |

All forces and vibration frequencies can be tuned in `<SUPERHOT VR>/UserData/MelonPreferences.cfg` under `[PSVR2_Triggers]` after launching the game once.

---

## Installation (Linux / Proton)

> **Prerequisite:** Make sure you have already installed the `udev` rule and downloaded `PSVR2-Triggers-x86_64.AppImage` (see the [main README](../../README.md)).

### Step 1: Install MelonLoader into SUPERHOT VR

1. Download **`MelonLoader.x64.zip`** (v0.6.6 or v0.7.x) from [LavaGang/MelonLoader Releases](https://github.com/LavaGang/MelonLoader/releases).
2. Extract its contents directly into your SUPERHOT VR installation folder:
   ```text
   ~/.local/share/Steam/steamapps/common/SUPERHOT VR/
   ```
   *(You should see `winhttp.dll` and `MelonLoader/` next to `SUPERHOT_VR.exe`.)*
3. **Linux / Proton requirement:** Download Microsoft's portable **Windows x64 .NET 6.0 Runtime** (`dotnet-runtime-6.0.36-win-x64.zip` from [dotnet.microsoft.com](https://dotnet.microsoft.com/en-us/download/dotnet/6.0)) and extract it into:
   ```text
   ~/.local/share/Steam/steamapps/common/SUPERHOT VR/MelonLoader/Dependencies/dotnet/
   ```
4. In Steam → **SUPERHOT VR → Properties → Launch Options**, add:
   ```text
   WINEDLLOVERRIDES="winhttp=n,b" %command%
   ```
5. Launch **SUPERHOT VR** once until the menu appears, then quit. MelonLoader will automatically generate the required folders (`Mods/`, `UserData/`, and `MelonLoader/Il2CppAssemblies/`).

### Step 2: Install the Mod DLL

#### Option A — Download Prebuilt DLL *(Recommended)*
1. Download **`SuperhotVR_PSVR2Triggers.dll`** from this repository's [**GitHub Releases**](https://github.com/samisamcio/psvr2-sense-adaptive-triggers-linux/releases).
2. Copy it into your SUPERHOT VR `Mods/` folder:
   ```text
   ~/.local/share/Steam/steamapps/common/SUPERHOT VR/Mods/SuperhotVR_PSVR2Triggers.dll
   ```

#### Option B — Build from Source
Requires the `.NET SDK` (`sudo pacman -S dotnet-sdk` on Arch/CachyOS) and having run Step 1 once so `MelonLoader/Il2CppAssemblies/` exists:

```bash
cd mods/SuperhotVR-PSVR2Triggers
dotnet build -c Release
cp bin/Release/net6.0/SuperhotVR_PSVR2Triggers.dll \
  "$HOME/.local/share/Steam/steamapps/common/SUPERHOT VR/Mods/"
```
*(If your Steam library is in a custom location, pass `-p:GameDir="/path/to/SUPERHOT VR"` to `dotnet build`.)*

---

## Step 3: Play!

1. Start **`PSVR2-Triggers-x86_64.AppImage`** (GUI or `./PSVR2-Triggers-x86_64.AppImage --daemon`) and verify both PSVR2 Sense controllers are connected.
2. Launch **SUPERHOT VR** from Steam.
3. Pick up a pistol, shotgun, or Uzi — each hand's PSVR2 Sense trigger adapts in real time!
