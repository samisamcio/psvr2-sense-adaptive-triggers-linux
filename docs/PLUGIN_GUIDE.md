# Creating & Publishing JSON Game Plugins

The **PSVR2-Triggers AppImage** includes a dynamic **Games & Plugins Hub** that automatically syncs plugins from this repository's [`plugins/catalog.json`](../plugins/catalog.json) whenever a user clicks **Refresh Plugins from GitHub**.

That means **anyone** can add support for a new VR game with a single small `.json` file — no Rust code and no AppImage rebuild needed!

---

## Easiest Way: Built-in Universal Plugin Creator Wizard (UE4 + Unity — No Terminal Required!)

Open **`PSVR2-Triggers-x86_64.AppImage`** → **Games** tab → **Universal Plugin Creator Wizard (UE4 + Unity)**:

1. Click **Scan Steam UE4 & Unity Games** (or paste the path to any UE4 `*-Win64-Shipping.exe` or Unity game `.exe`) and click **Step 1: Detect Engine & Scan .exe**.
   - **Unreal Engine 4:** Automatically scans the binary for `FNamePool`, `GUObjectArray`, and `GWorld` RVAs.
   - **Unity (IL2CPP & Mono):** Automatically detects `GameAssembly.dll` (IL2CPP) or `mono-2.0-bdwgc.dll` (Mono) — no static RVA scan needed!
2. Launch the game in VR and enter a playable level (keep the 5-second countdown + audio beep enabled so you don't need to take off your headset):
   - Click **1. Snapshot Empty Hands** while holding nothing.
   - Click **2. Snapshot Holding Weapon** while holding a gun in your **Right hand**.
   - Click **3. Snapshot After 1 Shot** and fire 1 bullet **during** the 5s countdown (before the high beep).
   - *(Optional)* Pick any of the 13+ presets or tune custom trigger sliders (**Test Feel (Right)**), switch to another weapon, and click **+ Record Weapon Variant**.
3. The live Memory Diff automatically detects hands, held weapon chains, ammo, and weapon class names and generates the complete `.json` plugin.
4. Click **Done — Save & Enable Locally** to test immediately, or click **Publish to GitHub (Share with Everyone)** to open a pre-filled GitHub Create File / Pull Request page in your browser!
5. Need to add more guns later? Click **Edit Plugin** on any card → pick a preset/custom sliders → **Record Weapon in Hand (5s Timer)** — saves and hot-reloads live in-game!

---

## Manual CLI Workflow: Zero-Mod Unreal Engine 4 Plugin (`ue4_memory`)

Works on singleplayer **Unreal Engine 4.25–4.27** VR games without modifying any game files or injecting DLLs. The AppImage reads live UE4 reflection (`FNamePool`, `GWorld`, `UClass -> FProperty`) read-only via Linux `process_vm_readv`.

### Step 1: Scan the game's `.exe` for UE4 Global RVAs
Locate the game's `*-Win64-Shipping.exe` inside your Steam library and run:

```bash
./PSVR2-Triggers-x86_64.AppImage --memwatch scan-exe "/path/to/MyGame-Win64-Shipping.exe"
```

It will print three hex RVAs:
- `fname_pool_rva`
- `guobject_array_rva`
- `gworld_rva`

### Step 2: Inspect live weapon & hand properties while playing
Make sure memory read permission is enabled (click **Grant Memory Read Permission** in the AppImage `Games` tab), launch the game, **hold a weapon in your hand**, and run:

```bash
./PSVR2-Triggers-x86_64.AppImage --memwatch inspect-ue4 \
  MyGame-Win64-Shipping.exe <fname_pool_rva> <guobject_array_rva> <gworld_rva>
```

Look at the printed properties on `Pawn` and its hand/weapon subobjects:
- Left/Right hand controller properties (e.g. `LeftController`, `RightController`),
- Held weapon object property (e.g. `PistolInHand`, `HeldWeapon`, `CurrentWeapon`),
- Optional equipped bool (e.g. `isEquiped`) — omit if `weapon_prop` becomes `null` when empty!
- Optional ammo properties (`CurrentAmmo`, `MaxAmmo`, `InfiniteAmmo`),
- Either a numeric `weapon_type_prop` (e.g. `WeaponType`: `0`, `1`, `2`) **or** omit `weapon_type_prop` to match weapons automatically by their UE4 class name substring (e.g. `"pistol"`, `"shotgun"`, `"uzi"`, `"rifle"`, `"bow"`).

### Step 3: Create `plugins/<your_game>.json`
Example (`plugins/stride_vr.json`):

```json
{
  "id": "stride_vr",
  "name": "STRIDE VR",
  "type": "ue4_memory",
  "version": "1.0.0",
  "author": "your_github_username",
  "official": false,
  "singleplayer_only": true,
  "engine": "Unreal Engine 4.27",
  "description": "Zero-mod read-only UE 4.27 memory watcher for STRIDE VR.",
  "process": "StrideClient-Win64-Shipping.exe",
  "globals": {
    "fname_pool_rva": "0x05155980",
    "guobject_array_rva": "0x05191cb0",
    "gworld_rva": "0x052d5a00"
  },
  "hands": {
    "left_controller_prop": "LeftController",
    "right_controller_prop": "RightController",
    "weapon_prop": "PistolInHand",
    "equipped_prop": "isEquiped",
    "ammo_prop": "CurrentAmmo",
    "max_ammo_prop": "MaxAmmo",
    "infinite_ammo_prop": "InfiniteAmmo",
    "weapon_type_prop": "WeaponType"
  },
  "profiles": {
    "0": { "label": "Pistol", "mode": "weapon", "start_position": 2, "end_position": 4, "strength": 3 },
    "1": { "label": "UZI / SMG", "mode": "vibration", "position": 2, "amplitude": 7, "frequency": 35 },
    "2": { "label": "Shotgun", "mode": "weapon", "start_position": 2, "end_position": 8, "strength": 8 }
  },
  "default_profile": {
    "label": "Pistol", "mode": "weapon", "start_position": 2, "end_position": 4, "strength": 3
  }
}
```

### Step 4: Test locally right away!
Drop your `.json` file into:
```text
~/.config/psvr2-triggers/plugins/my_game.json
```
Restart the AppImage (or test from CLI with `./PSVR2-Triggers-x86_64.AppImage --memwatch watch-plugin ~/.config/psvr2-triggers/plugins/my_game.json`), open the **Games** tab, enable your new card, and test in VR!

---

## Plugin Type 2: Zero-Mod Unity (IL2CPP & Mono) Plugin (`unity_memory`)

Works on singleplayer **Unity IL2CPP** (`GameAssembly.dll`) and **Unity Mono** (`mono-2.0-bdwgc.dll`) VR games with **zero mods and zero DLL injection**! The AppImage reads live Unity runtime metadata directly from the DLL's PE exports via read-only `process_vm_readv` and follows static singletons (e.g. `Player.local -> handRight -> weapon`) or static `List<T>` hand collections (e.g. `VRHandController.all`).

You can inspect live Unity singletons & lists from CLI with:

```bash
./PSVR2-Triggers-x86_64.AppImage --memwatch inspect-unity MyUnityGame.exe
```

Example `unity_memory` plugin JSON (singleton style — set `"root_is_list": true` + `"is_left_field"` + `"weapon_chain"` for static `List<Hand>` style):

```json
{
  "id": "my_unity_vr_game",
  "name": "My Unity VR Game",
  "type": "unity_memory",
  "version": "1.0.0",
  "author": "your_github_username",
  "official": false,
  "singleplayer_only": true,
  "engine": "Unity Mono",
  "description": "Zero-mod read-only Unity adaptive triggers plugin.",
  "process": "MyUnityGame.exe",
  "unity": {
    "assembly": "Assembly-CSharp",
    "root_class": "Player",
    "root_static_field": "local",
    "root_is_list": false,
    "left_chain": ["handLeft", "heldWeapon"],
    "right_chain": ["handRight", "heldWeapon"],
    "ammo_field": "currentAmmo"
  },
  "profiles": {
    "pistol": { "label": "Pistol", "mode": "weapon", "start_position": 2, "end_position": 4, "strength": 3 },
    "shotgun": { "label": "Shotgun", "mode": "weapon", "start_position": 2, "end_position": 8, "strength": 8 },
    "smg": { "label": "SMG", "mode": "vibration", "position": 2, "amplitude": 7, "frequency": 35 }
  },
  "default_profile": { "label": "Other", "mode": "off" }
}
```

---

## Plugin Type 3: Auto-Install Native Game Mod (`native_mod`)

For Unity (MelonLoader) or custom-engine mods distributed as a `.dll` on GitHub Releases, create a `native_mod` plugin JSON so the AppImage can auto-detect the user's Steam folder and install MelonLoader + `.NET 6` + your `.dll` in one click:

```json
{
  "id": "superhot_vr",
  "name": "SUPERHOT VR",
  "type": "native_mod",
  "version": "0.1.0",
  "author": "your_github_username",
  "official": false,
  "engine": "Unity 2022.3 IL2CPP",
  "description": "MelonLoader IL2CPP adaptive triggers mod.",
  "steam_folder": "SUPERHOT VR",
  "exe_check": "SUPERHOT_VR.exe",
  "mod_loader": "melonloader_il2cpp_net6",
  "mod_dll_name": "SuperhotVR_PSVR2Triggers.dll",
  "mod_dll_url": "https://github.com/OWNER/REPO/releases/latest/download/SuperhotVR_PSVR2Triggers.dll",
  "melonloader_url": "https://github.com/LavaGang/MelonLoader/releases/latest/download/MelonLoader.x64.zip",
  "dotnet6_url": "https://builds.dotnet.microsoft.com/dotnet/Runtime/6.0.36/dotnet-runtime-6.0.36-win-x64.zip",
  "steam_launch_options": "WINEDLLOVERRIDES=\"winhttp=n,b\" %command%"
}
```

*(Note: for security, the AppImage only downloads mod binaries from `https://github.com/`, `https://raw.githubusercontent.com/`, and official Microsoft `.NET` CDN URLs.)*

---

## Publishing a Plugin so Everyone Gets It Automatically

1. Fork this repository on GitHub (or push directly if you are the maintainer).
2. Add your validated plugin file to `plugins/<your_game>.json`.
3. Add `"<your_game>.json"` to the `"plugins"` array inside [`plugins/catalog.json`](../plugins/catalog.json).
4. Open a **Pull Request** targeting `main`.

As soon as it is merged into `main`, every user worldwide can click **Refresh Plugins from GitHub** inside the AppImage **Games** tab and your game plugin appears immediately!
