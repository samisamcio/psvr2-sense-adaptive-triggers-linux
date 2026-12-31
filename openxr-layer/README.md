# Universal OpenXR API Layer (`XR_APILAYER_PSVR2_triggers`)

Zero-mod, anti-cheat-safe **Khronos OpenXR API Layer** that brings **PSVR2 Sense adaptive triggers** to **any OpenXR VR game** (including Proton/Wine VR games and OpenVR games running through Monado/xrizer/OpenComposite).

## How It Works

Instead of modifying game files or injecting into game memory, this standard OpenXR implicit layer sits between the game and your OpenXR runtime (Monado / Envision / SteamVR) and observes:

1. **Action Bindings (`xrSuggestInteractionProfileBindings`)** — automatically discovers which actions map to trigger, grip/squeeze, and haptic output on the Left and Right hands.
2. **Live Trigger & Grip Input (`xrGetActionStateFloat` / `xrGetActionStateBoolean`)** — knows when you are pulling the trigger or holding/releasing grip.
3. **Live Haptics (`xrApplyHapticFeedback`)** — detects recoil impulses, heavy bursts (shotguns/rifles), and rapid-fire cadence (full-auto SMGs/rifles).
4. **Realtime UDP Output** — sends deduplicated JSON commands to `psvr2-triggersd` / `PSVR2-Triggers-x86_64.AppImage` on `127.0.0.1:8766` and cleanly resets triggers on exit.

### Modes (`~/.config/psvr2-triggers/openxr-layer.conf`)

- **`smart` *(default)*:** Keeps triggers completely neutral in menus and when grabbing non-weapon items. When you fire a shot (strong haptic kick while pulling trigger), it automatically arms a crisp firearm break (`Weapon`) on that hand, escalates force on heavy kicks, switches to rapid **Full-Auto Vibration** on sustained/rapid fire, and disarms immediately when you release grip (or after an idle timeout in toggle-grip games).
- **`haptic_only`:** Translates OpenXR haptic pulses directly into trigger vibration.
- **`always_weapon`:** Always keeps a crisp firearm trigger break active on both hands (ideal for arcade wave shooters).
- **`off`:** Disables layer output.

## Install / Uninstall

Requires `gcc` and OpenXR headers (`openxr` package on Arch/CachyOS, `libopenxr-dev` on Debian/Ubuntu):

```bash
chmod +x openxr-layer/install-layer.sh openxr-layer/uninstall-layer.sh
./openxr-layer/install-layer.sh
```

To uninstall:
```bash
./openxr-layer/uninstall-layer.sh
```

## Disable Per-Game (e.g. When Using a Dedicated Native Mod)

Add to a game's Steam Launch Options:
```text
DISABLE_PSVR2_TRIGGERS_LAYER=1 %command%
```
Or list the game name under `disable_apps=` in `~/.config/psvr2-triggers/openxr-layer.conf`.

## Diagnostics

Live telemetry and detected actions are logged to `/tmp/psvr2-openxr-layer.log`.
