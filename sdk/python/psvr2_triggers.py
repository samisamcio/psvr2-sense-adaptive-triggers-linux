"""Zero-dependency Python 3 SDK for the PSVR2 Sense Adaptive Triggers API."""

from __future__ import annotations

import json
import socket
import urllib.request
from typing import Any


class Psvr2TriggersClient:
    """Client for `psvr2-triggersd` supporting realtime UDP (8766) and REST HTTP (8765)."""

    def __init__(self, host: str = "127.0.0.1", http_port: int = 8765, udp_port: int = 8766) -> None:
        self.host = host
        self.http_port = http_port
        self.udp_port = udp_port
        self._sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self._last: dict[str, str] = {}

    def status(self) -> dict[str, Any]:
        with urllib.request.urlopen(f"http://{self.host}:{self.http_port}/api/v1/status", timeout=2.0) as resp:
            return json.loads(resp.read().decode("utf-8"))

    def send_udp(self, hand: str, payload: dict[str, Any], force: bool = False) -> None:
        msg = dict(payload)
        msg.setdefault("hand", hand)
        raw = json.dumps(msg, separators=(",", ":"))
        if not force and self._last.get(hand) == raw:
            return
        self._last[hand] = raw
        self._sock.sendto(raw.encode("utf-8"), (self.host, self.udp_port))

    def reset(self) -> None:
        self._last.clear()
        self._sock.sendto(b'{"action":"reset"}', (self.host, self.udp_port))

    def off(self, hand: str = "both") -> None:
        self.send_udp(hand, {"mode": "off"})

    def feedback(self, hand: str, position: int = 2, strength: int = 6) -> None:
        self.send_udp(hand, {"mode": "feedback", "position": position, "strength": strength})

    def slope_feedback(
        self, hand: str, start_position: int = 1, end_position: int = 9, start_strength: int = 2, end_strength: int = 8
    ) -> None:
        self.send_udp(
            hand,
            {
                "mode": "slope_feedback",
                "start_position": start_position,
                "end_position": end_position,
                "start_strength": start_strength,
                "end_strength": end_strength,
            },
        )

    def weapon(self, hand: str, start_position: int = 2, end_position: int = 6, strength: int = 8) -> None:
        self.send_udp(
            hand,
            {
                "mode": "weapon",
                "start_position": start_position,
                "end_position": end_position,
                "strength": strength,
            },
        )

    def vibration(self, hand: str, position: int = 2, amplitude: int = 6, frequency: int = 30) -> None:
        self.send_udp(
            hand,
            {"mode": "vibration", "position": position, "amplitude": amplitude, "frequency": frequency},
        )

    def bow(self, hand: str, start_position: int = 1, end_position: int = 7, strength: int = 7, snap_force: int = 7) -> None:
        self.send_udp(
            hand,
            {
                "mode": "bow",
                "start_position": start_position,
                "end_position": end_position,
                "strength": strength,
                "snap_force": snap_force,
            },
        )

    def machine(
        self,
        hand: str,
        start_position: int = 1,
        end_position: int = 9,
        amplitude_a: int = 5,
        amplitude_b: int = 7,
        frequency: int = 40,
        period: int = 5,
    ) -> None:
        self.send_udp(
            hand,
            {
                "mode": "machine",
                "start_position": start_position,
                "end_position": end_position,
                "amplitude_a": amplitude_a,
                "amplitude_b": amplitude_b,
                "frequency": frequency,
                "period": period,
            },
        )

    def preset(self, hand: str, name: str) -> None:
        self.send_udp(hand, {"preset": name})

    def close(self) -> None:
        self._sock.close()


if __name__ == "__main__":
    client = Psvr2TriggersClient()
    print("Daemon status:", client.status().get("connected_count"), "controller(s) connected")
    client.close()
