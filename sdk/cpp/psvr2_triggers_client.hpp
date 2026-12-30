// psvr2_triggers_client.hpp — Header-only C++17 realtime UDP client for the
// PSVR2 Sense Adaptive Triggers API (`psvr2-triggersd`, default 127.0.0.1:8766).
// Works on both Linux (POSIX sockets) and Windows/Proton VR mods (Winsock2).
//
// For direct in-process hidraw control without the daemon, link `libpsvr2_triggers.so`
// with `include/psvr2_triggers.h` instead.

#pragma once

#include <algorithm>
#include <cstdint>
#include <sstream>
#include <string>

#ifdef _WIN32
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <winsock2.h>
  #include <ws2tcpip.h>
  #pragma comment(lib, "ws2_32.lib")
#else
  #include <arpa/inet.h>
  #include <netinet/in.h>
  #include <sys/socket.h>
  #include <unistd.h>
#endif

namespace psvr2 {

enum class Hand { Left, Right, Both };

inline const char* hand_name(Hand h) {
    switch (h) {
        case Hand::Left:  return "left";
        case Hand::Right: return "right";
        default:          return "both";
    }
}

class TriggersClient {
public:
    explicit TriggersClient(const std::string& host = "127.0.0.1", uint16_t udp_port = 8766) {
#ifdef _WIN32
        WSADATA wsa{};
        WSAStartup(MAKEWORD(2, 2), &wsa);
        sock_ = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
#else
        sock_ = ::socket(AF_INET, SOCK_DGRAM, 0);
#endif
        addr_.sin_family = AF_INET;
        addr_.sin_port = htons(udp_port);
        inet_pton(AF_INET, host.c_str(), &addr_.sin_addr);
    }

    ~TriggersClient() {
#ifdef _WIN32
        if (sock_ != INVALID_SOCKET) closesocket(sock_);
        WSACleanup();
#else
        if (sock_ >= 0) ::close(sock_);
#endif
    }

    TriggersClient(const TriggersClient&) = delete;
    TriggersClient& operator=(const TriggersClient&) = delete;

    void reset() {
        send_raw(Hand::Both, R"({"action":"reset"})", true);
    }

    void set_off(Hand hand, bool force = false) {
        std::ostringstream os;
        os << R"({"hand":")" << hand_name(hand) << R"(","mode":"off"})";
        send_raw(hand, os.str(), force);
    }

    void set_feedback(Hand hand, int pos, int strength, bool force = false) {
        std::ostringstream os;
        os << R"({"hand":")" << hand_name(hand) << R"(","mode":"feedback","position":)"
           << std::clamp(pos, 0, 9) << R"(,"strength":)" << std::clamp(strength, 0, 8) << "}";
        send_raw(hand, os.str(), force);
    }

    void set_weapon(Hand hand, int start = 2, int end = 6, int strength = 8, bool force = false) {
        std::ostringstream os;
        os << R"({"hand":")" << hand_name(hand) << R"(","mode":"weapon","start_position":)"
           << std::clamp(start, 2, 7) << R"(,"end_position":)" << std::clamp(end, 3, 8)
           << R"(,"strength":)" << std::clamp(strength, 1, 8) << "}";
        send_raw(hand, os.str(), force);
    }

    void set_vibration(Hand hand, int pos = 2, int amp = 6, int freq_hz = 30, bool force = false) {
        std::ostringstream os;
        os << R"({"hand":")" << hand_name(hand) << R"(","mode":"vibration","position":)"
           << std::clamp(pos, 0, 9) << R"(,"amplitude":)" << std::clamp(amp, 1, 8)
           << R"(,"frequency":)" << std::clamp(freq_hz, 1, 255) << "}";
        send_raw(hand, os.str(), force);
    }

    void set_bow(Hand hand, int start = 1, int end = 7, int strength = 7, int snap = 7, bool force = false) {
        std::ostringstream os;
        os << R"({"hand":")" << hand_name(hand) << R"(","mode":"bow","start_position":)"
           << std::clamp(start, 0, 7) << R"(,"end_position":)" << std::clamp(end, 1, 8)
           << R"(,"strength":)" << std::clamp(strength, 1, 8)
           << R"(,"snap_force":)" << std::clamp(snap, 1, 8) << "}";
        send_raw(hand, os.str(), force);
    }

    void set_preset(Hand hand, const std::string& preset, bool force = false) {
        std::ostringstream os;
        os << R"({"hand":")" << hand_name(hand) << R"(","preset":")" << preset << R"("})";
        send_raw(hand, os.str(), force);
    }

    void send_raw(Hand hand, const std::string& json_payload, bool force = false) {
        if (!force) {
            if (hand == Hand::Left && last_left_ == json_payload) return;
            if (hand == Hand::Right && last_right_ == json_payload) return;
            if (hand == Hand::Both && last_left_ == json_payload && last_right_ == json_payload) return;
        }
        if (hand == Hand::Left || hand == Hand::Both) last_left_ = json_payload;
        if (hand == Hand::Right || hand == Hand::Both) last_right_ = json_payload;

#ifdef _WIN32
        if (sock_ == INVALID_SOCKET) return;
        sendto(sock_, json_payload.c_str(), static_cast<int>(json_payload.size()), 0,
               reinterpret_cast<const sockaddr*>(&addr_), sizeof(addr_));
#else
        if (sock_ < 0) return;
        ::sendto(sock_, json_payload.data(), json_payload.size(), 0,
                 reinterpret_cast<const sockaddr*>(&addr_), sizeof(addr_));
#endif
    }

private:
#ifdef _WIN32
    SOCKET sock_ = INVALID_SOCKET;
#else
    int sock_ = -1;
#endif
    sockaddr_in addr_{};
    std::string last_left_;
    std::string last_right_;
};

} // namespace psvr2
