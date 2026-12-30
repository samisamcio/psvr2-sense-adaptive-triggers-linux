// Psvr2TriggersClient.cs — Single-file, zero-dependency C# SDK for the
// PSVR2 Sense Adaptive Triggers API (works in Unity, BepInEx, MelonLoader,
// Godot C#, .NET Framework 4.x, .NET 8+, and Windows VR games via Proton/Wine).
//
// Usage:
//   using var psvr2 = new Psvr2TriggersClient();
//   psvr2.SetWeapon(Psvr2Hand.Right, start: 2, end: 6, strength: 8);
//   psvr2.SetBow(Psvr2Hand.Left, start: 1, end: 7, strength: 7, snapForce: 7);
//   psvr2.Reset();

using System;
using System.Net.Sockets;
using System.Text;

namespace Psvr2Triggers
{
    public enum Psvr2Hand
    {
        Left,
        Right,
        Both
    }

    public sealed class Psvr2TriggersClient : IDisposable
    {
        private readonly UdpClient _udp;
        private readonly string _host;
        private readonly int _udpPort;
        private string _lastLeftPayload = string.Empty;
        private string _lastRightPayload = string.Empty;

        /// <summary>
        /// Creates a realtime UDP client targeting `psvr2-triggersd` (default 127.0.0.1:8766).
        /// Fire-and-forget UDP adds &lt;0.1 ms latency and never stalls a VR render loop.
        /// </summary>
        public Psvr2TriggersClient(string host = "127.0.0.1", int udpPort = 8766)
        {
            _host = host;
            _udpPort = udpPort;
            _udp = new UdpClient();
        }

        private static string HandName(Psvr2Hand hand) => hand switch
        {
            Psvr2Hand.Left => "left",
            Psvr2Hand.Right => "right",
            _ => "both"
        };

        /// <summary>Turns off adaptive resistance (0x05).</summary>
        public void SetOff(Psvr2Hand hand, bool force = false)
            => SendJson(hand, $"{{\"hand\":\"{HandName(hand)}\",\"mode\":\"off\"}}", force);

        /// <summary>Resets both controllers to Off (0x05).</summary>
        public void Reset()
            => SendJson(Psvr2Hand.Both, "{\"action\":\"reset\"}", force: true);

        /// <summary>Constant resistance from position (0..9) with strength (0..8) (0x21).</summary>
        public void SetFeedback(Psvr2Hand hand, int position, int strength, bool force = false)
            => SendJson(hand,
                $"{{\"hand\":\"{HandName(hand)}\",\"mode\":\"feedback\",\"position\":{Clamp(position, 0, 9)},\"strength\":{Clamp(strength, 0, 8)}}}",
                force);

        /// <summary>Linearly ramping resistance between start and end zones (0x21).</summary>
        public void SetSlopeFeedback(Psvr2Hand hand, int startPos, int endPos, int startStrength, int endStrength, bool force = false)
            => SendJson(hand,
                $"{{\"hand\":\"{HandName(hand)}\",\"mode\":\"slope_feedback\",\"start_position\":{Clamp(startPos, 0, 8)},\"end_position\":{Clamp(endPos, 1, 9)},\"start_strength\":{Clamp(startStrength, 1, 8)},\"end_strength\":{Clamp(endStrength, 1, 8)}}}",
                force);

        /// <summary>Per-zone 10-element resistance array (each value 0..8) (0x21).</summary>
        public void SetMultiplePositionFeedback(Psvr2Hand hand, int[] strengths10, bool force = false)
        {
            if (strengths10 == null || strengths10.Length < 10)
                throw new ArgumentException("Expected 10 zone strengths (0..8).", nameof(strengths10));
            var sb = new StringBuilder();
            for (int i = 0; i < 10; i++)
            {
                if (i > 0) sb.Append(',');
                sb.Append(Clamp(strengths10[i], 0, 8));
            }
            SendJson(hand, $"{{\"hand\":\"{HandName(hand)}\",\"mode\":\"multi_feedback\",\"strengths\":[{sb}]}}", force);
        }

        /// <summary>Semi-auto firearm trigger break/click (0x25).</summary>
        public void SetWeapon(Psvr2Hand hand, int start = 2, int end = 6, int strength = 8, bool force = false)
            => SendJson(hand,
                $"{{\"hand\":\"{HandName(hand)}\",\"mode\":\"weapon\",\"start_position\":{Clamp(start, 2, 7)},\"end_position\":{Clamp(end, 3, 8)},\"strength\":{Clamp(strength, 1, 8)}}}",
                force);

        /// <summary>Full-auto / rumble vibration past position (0..9) (0x26).</summary>
        public void SetVibration(Psvr2Hand hand, int position = 2, int amplitude = 6, int frequencyHz = 30, bool force = false)
            => SendJson(hand,
                $"{{\"hand\":\"{HandName(hand)}\",\"mode\":\"vibration\",\"position\":{Clamp(position, 0, 9)},\"amplitude\":{Clamp(amplitude, 1, 8)},\"frequency\":{Clamp(frequencyHz, 1, 255)}}}",
                force);

        /// <summary>Bowstring pull tension + snap-back (0x22).</summary>
        public void SetBow(Psvr2Hand hand, int start = 1, int end = 7, int strength = 7, int snapForce = 7, bool force = false)
            => SendJson(hand,
                $"{{\"hand\":\"{HandName(hand)}\",\"mode\":\"bow\",\"start_position\":{Clamp(start, 0, 7)},\"end_position\":{Clamp(end, 1, 8)},\"strength\":{Clamp(strength, 1, 8)},\"snap_force\":{Clamp(snapForce, 1, 8)}}}",
                force);

        /// <summary>Rhythmic dual-pulse galloping resistance (0x23).</summary>
        public void SetGalloping(Psvr2Hand hand, int start = 1, int end = 8, int firstFoot = 2, int secondFoot = 5, int frequencyHz = 15, bool force = false)
            => SendJson(hand,
                $"{{\"hand\":\"{HandName(hand)}\",\"mode\":\"galloping\",\"start_position\":{Clamp(start, 0, 8)},\"end_position\":{Clamp(end, 1, 9)},\"first_foot\":{Clamp(firstFoot, 0, 6)},\"second_foot\":{Clamp(secondFoot, 1, 7)},\"frequency\":{Clamp(frequencyHz, 1, 255)}}}",
                force);

        /// <summary>Heavy machinery oscillating feedback (0x27).</summary>
        public void SetMachine(Psvr2Hand hand, int start = 1, int end = 9, int ampA = 5, int ampB = 7, int frequencyHz = 40, int period = 5, bool force = false)
            => SendJson(hand,
                $"{{\"hand\":\"{HandName(hand)}\",\"mode\":\"machine\",\"start_position\":{Clamp(start, 1, 8)},\"end_position\":{Clamp(end, 2, 9)},\"amplitude_a\":{Clamp(ampA, 0, 7)},\"amplitude_b\":{Clamp(ampB, 0, 7)},\"frequency\":{Clamp(frequencyHz, 1, 255)},\"period\":{Clamp(period, 0, 255)}}}",
                force);

        /// <summary>Applies a named built-in preset (pistol, shotgun, rifle_auto, bow, chainsaw, heavy_resistance, soft_wall, off).</summary>
        public void SetPreset(Psvr2Hand hand, string presetName, bool force = false)
            => SendJson(hand, $"{{\"hand\":\"{HandName(hand)}\",\"preset\":\"{presetName}\"}}", force);

        /// <summary>
        /// Sends a JSON command with automatic per-hand deduplication so mods can safely
        /// call SetWeapon() inside Unity Update() without flooding Bluetooth.
        /// </summary>
        public void SendJson(Psvr2Hand hand, string jsonPayload, bool force = false)
        {
            if (!force)
            {
                if (hand == Psvr2Hand.Left && _lastLeftPayload == jsonPayload) return;
                if (hand == Psvr2Hand.Right && _lastRightPayload == jsonPayload) return;
                if (hand == Psvr2Hand.Both && _lastLeftPayload == jsonPayload && _lastRightPayload == jsonPayload) return;
            }

            if (hand == Psvr2Hand.Left || hand == Psvr2Hand.Both) _lastLeftPayload = jsonPayload;
            if (hand == Psvr2Hand.Right || hand == Psvr2Hand.Both) _lastRightPayload = jsonPayload;

            try
            {
                byte[] bytes = Encoding.UTF8.GetBytes(jsonPayload);
                _udp.Send(bytes, bytes.Length, _host, _udpPort);
            }
            catch
            {
                // Non-fatal: game keeps running smoothly if daemon isn't started.
            }
        }

        private static int Clamp(int v, int min, int max) => v < min ? min : (v > max ? max : v);

        public void Dispose()
        {
            try { _udp.Dispose(); } catch { }
        }
    }
}
