// SuperhotPsvr2Mod.cs — PSVR2 Sense Adaptive Triggers mod for SUPERHOT VR (Unity 2022.3 IL2CPP)
// Built for MelonLoader 0.6.6+ / 0.7.x (.NET 6 IL2CPP) using our Psvr2TriggersClient UDP SDK.
//
// Weapon mapping (configurable via UserData/MelonPreferences.cfg):
//   - PistolGun          -> crisp firearm break/click (Weapon 0x25)
//   - ShotGun            -> heavy shotgun break (Weapon 0x25)
//   - UziGun / MachineGun-> rapid full-auto trigger vibration (Vibration 0x26)
//   - CrossbowGun        -> bowstring pull + snap-back (Bow 0x22)
//   - BazookaGun         -> heavy launcher break (Weapon 0x25)
//   - Empty magazine     -> loose/neutral trigger so you immediately feel empty ammo
//   - Non-firearm items  -> neutral trigger (Off 0x05)
//   - MindDeathWave      -> oscillating dual-hand pulse (Machine 0x27)

using System;
using Il2Cpp;
using MelonLoader;
using Psvr2Triggers;
using UnityEngine;

[assembly: MelonInfo(typeof(SuperhotVR_PSVR2Triggers.SuperhotPsvr2Mod), "SUPERHOT VR PSVR2 Triggers", "0.1.0", "samisamcio")]
[assembly: MelonGame("SUPERHOT_Team", "SUPERHOT_VR")]

namespace SuperhotVR_PSVR2Triggers
{
    public class SuperhotPsvr2Mod : MelonMod
    {
        private Psvr2TriggersClient _client;
        private float _nextPollTime;

        // Configurable MelonPreferences (UserData/MelonPreferences.cfg)
        private MelonPreferences_Category _prefs;
        private MelonPreferences_Entry<string> _apiHost;
        private MelonPreferences_Entry<int> _apiUdpPort;
        private MelonPreferences_Entry<bool> _enableMod;
        private MelonPreferences_Entry<bool> _enableMindwave;
        private MelonPreferences_Entry<int> _pistolStrength;
        private MelonPreferences_Entry<int> _shotgunStrength;
        private MelonPreferences_Entry<int> _uziAmplitude;
        private MelonPreferences_Entry<int> _uziFrequency;

        public override void OnInitializeMelon()
        {
            _prefs = MelonPreferences.CreateCategory("PSVR2_Triggers", "PSVR2 Sense Adaptive Triggers");
            _apiHost = _prefs.CreateEntry("ApiHost", "127.0.0.1", "Daemon host (127.0.0.1 works across Proton)");
            _apiUdpPort = _prefs.CreateEntry("ApiUdpPort", 8766, "Realtime UDP API port of psvr2-triggersd");
            _enableMod = _prefs.CreateEntry("Enabled", true, "Enable adaptive triggers in SUPERHOT VR");
            _enableMindwave = _prefs.CreateEntry("EnableMindwave", true, "Pulse both triggers during Mindwave");
            _pistolStrength = _prefs.CreateEntry("PistolStrength", 6, "Pistol trigger break force (1-8)");
            _shotgunStrength = _prefs.CreateEntry("ShotgunStrength", 8, "Shotgun trigger break force (1-8)");
            _uziAmplitude = _prefs.CreateEntry("UziAmplitude", 7, "Uzi / MachineGun vibration amplitude (1-8)");
            _uziFrequency = _prefs.CreateEntry("UziFrequencyHz", 32, "Uzi / MachineGun vibration frequency in Hz (1-255)");

            _client = new Psvr2TriggersClient(_apiHost.Value, _apiUdpPort.Value);
            _client.Reset();
            LoggerInstance.Msg($"PSVR2 Sense Adaptive Triggers initialized -> UDP {_apiHost.Value}:{_apiUdpPort.Value}");
        }

        public override void OnUpdate()
        {
            if (!_enableMod.Value || _client == null)
                return;

            // Poll at ~40 Hz using unscaledTime (SUPERHOT slows Time.timeScale dramatically!)
            float now = Time.unscaledTime;
            if (now < _nextPollTime)
                return;
            _nextPollTime = now + 0.025f;

            try
            {
                // 1. Check Mindwave (head-popping dual-hand power)
                if (_enableMindwave.Value && IsMindwaveActive())
                {
                    _client.SetMachine(
                        Psvr2Hand.Both,
                        start: 1,
                        end: 9,
                        ampA: 4,
                        ampB: 7,
                        frequencyHz: 35,
                        period: 5
                    );
                    return;
                }

                // 2. Inspect both VR hands via VRHandController.all
                var hands = VRHandController.all;
                if (hands == null || hands.Count == 0)
                {
                    _client.SetOff(Psvr2Hand.Both);
                    return;
                }

                bool sawLeft = false;
                bool sawRight = false;

                for (int i = 0; i < hands.Count; i++)
                {
                    var hand = hands[i];
                    if (hand == null || !hand.isActiveAndEnabled)
                        continue;

                    Psvr2Hand side = hand.IsLeftHand ? Psvr2Hand.Left : Psvr2Hand.Right;
                    if (side == Psvr2Hand.Left) sawLeft = true;
                    else sawRight = true;

                    ApplyEffectForHand(side, hand);
                }

                if (!sawLeft) _client.SetOff(Psvr2Hand.Left);
                if (!sawRight) _client.SetOff(Psvr2Hand.Right);
            }
            catch (Exception ex)
            {
                // Keep gameplay smooth even during scene transitions or destroyed objects
                LoggerInstance.Warning($"Trigger poll warning: {ex.Message}");
            }
        }

        private bool IsMindwaveActive()
        {
            var mdw = MindDeathWaveSystem.instance;
            return mdw != null && mdw.AnyDeathWaveActive;
        }

        private void ApplyEffectForHand(Psvr2Hand side, VRHandController hand)
        {
            var pickup = hand.CurrentPickup;
            if (pickup == null || !pickup.IsAlive)
            {
                _client.SetOff(side);
                return;
            }

            // Locate the held Gun via PickupProxy (supports direct Gun, GunPickupObject, or GameObject hierarchy)
            Gun gun = pickup.Gun;
            if (gun == null && pickup.GunPickupObject != null)
            {
                gun = pickup.GunPickupObject.GunScript;
                if (gun == null)
                    gun = pickup.GunPickupObject.Gun;
            }
            if (gun == null && pickup.GameObject != null)
            {
                gun = pickup.GameObject.GetComponentInChildren<Gun>();
            }

            if (gun != null)
            {
                // Empty magazine -> immediately release resistance so the player feels it is dry
                if (!gun.InfiniteAmmo && gun.ammoCount <= 0)
                {
                    _client.SetOff(side);
                    return;
                }

                // Uzi / MachineGun -> rapid full-auto trigger vibration
                if (gun.TryCast<UziGun>() != null || gun.TryCast<MachineGun>() != null)
                {
                    _client.SetVibration(
                        side,
                        position: 2,
                        amplitude: _uziAmplitude.Value,
                        frequencyHz: _uziFrequency.Value
                    );
                    return;
                }

                // Shotgun -> heavy, stiff trigger break
                if (gun.TryCast<ShotGun>() != null)
                {
                    _client.SetWeapon(side, start: 3, end: 7, strength: _shotgunStrength.Value);
                    return;
                }

                // Crossbow -> bowstring tension + snap
                if (gun.TryCast<CrossbowGun>() != null)
                {
                    _client.SetBow(side, start: 1, end: 7, strength: 7, snapForce: 7);
                    return;
                }

                // Bazooka -> heavy resistance wall + break
                if (gun.TryCast<BazookaGun>() != null)
                {
                    _client.SetWeapon(side, start: 4, end: 8, strength: 8);
                    return;
                }

                // PistolGun (and default fallback for any firearm)
                _client.SetWeapon(side, start: 2, end: 5, strength: _pistolStrength.Value);
                return;
            }

            // Non-firearm held objects (knife, katana, bottle, ashtray, shuriken, etc.) -> neutral trigger
            _client.SetOff(side);
        }

        public override void OnSceneWasUnloaded(int buildIndex, string sceneName)
        {
            _client?.Reset();
        }

        public override void OnApplicationQuit()
        {
            _client?.Reset();
            _client?.Dispose();
            _client = null;
        }

        public override void OnDeinitializeMelon()
        {
            _client?.Reset();
            _client?.Dispose();
            _client = null;
        }
    }
}
