// psvr2_openxr_layer.c — Universal OpenXR API Layer for PSVR2 Sense Adaptive Triggers
//
// Intercepts standard OpenXR calls (xrApplyHapticFeedback, xrGetActionStateFloat/Boolean,
// xrSuggestInteractionProfileBindings, xrSyncActions) across native Linux and Proton/Wine
// OpenXR/OpenVR-bridged VR games, and streams adaptive trigger commands over localhost UDP
// (127.0.0.1:8766) to psvr2-triggersd / PSVR2-Triggers-x86_64.AppImage.
//
// 100% Khronos OpenXR spec compliant — no memory injection, no game modification.

#define _GNU_SOURCE
#include <arpa/inet.h>
#include <ctype.h>
#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <netinet/in.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define XR_NO_PROTOTYPES
#include <openxr/openxr.h>
#include <openxr/openxr_loader_negotiation.h>

#define LAYER_NAME "XR_APILAYER_PSVR2_triggers"
#define MAX_PATHS 512
#define MAX_ACTIONS 256
#define HAPTIC_HISTORY_LEN 8

typedef enum {
    HAND_UNKNOWN = 0,
    HAND_LEFT = 1,
    HAND_RIGHT = 2,
    HAND_BOTH = 3
} HandMask;

typedef enum {
    ROLE_NONE = 0,
    ROLE_TRIGGER = 1 << 0,
    ROLE_GRIP = 1 << 1,
    ROLE_HAPTIC = 1 << 2
} ActionRole;

typedef enum {
    LAYER_MODE_SMART = 0,
    LAYER_MODE_HAPTIC_ONLY = 1,
    LAYER_MODE_ALWAYS_WEAPON = 2,
    LAYER_MODE_OFF = 3
} LayerMode;

typedef struct {
    XrPath path;
    char str[256];
    HandMask hand;
} PathEntry;

typedef struct {
    XrAction action;
    char name[128];
    uint32_t roles;
    HandMask bound_hand;
} ActionEntry;

typedef struct {
    float trigger_value;
    bool trigger_active;
    bool grip_held;
    bool prev_grip_held;
    bool grip_seen;

    // Recent haptic timestamps (ms) for rapid-fire / full-auto detection
    uint64_t haptic_times[HAPTIC_HISTORY_LEN];
    int haptic_count;
    uint64_t last_haptic_ms;
    float last_haptic_amp;
    float last_haptic_freq;
    uint64_t last_haptic_dur_ms;

    // Smart firearm state
    bool firearm_armed;
    uint64_t armed_since_ms;
    uint64_t last_shot_ms;
    int weapon_strength;

    // Rapid-fire vibration hold window
    uint64_t auto_vib_until_ms;
    int auto_vib_amp;
    int auto_vib_freq;

    // Deduplicated UDP payload cache
    char last_payload[256];
} HandState;

typedef struct {
    LayerMode mode;
    char udp_host[64];
    int udp_port;
    int weapon_strength;
    int heavy_strength;
    uint64_t armed_timeout_ms;
    char disable_apps[512];
} LayerConfig;

typedef struct {
    pthread_mutex_t lock;
    bool initialized;
    bool disabled_for_app;
    char app_name[XR_MAX_APPLICATION_NAME_SIZE];
    char engine_name[XR_MAX_ENGINE_NAME_SIZE];

    LayerConfig cfg;

    // Downstream OpenXR function pointers
    XrInstance instance;
    PFN_xrGetInstanceProcAddr next_gipa;
    PFN_xrDestroyInstance next_destroy_instance;
    PFN_xrDestroySession next_destroy_session;
    PFN_xrStringToPath next_string_to_path;
    PFN_xrCreateAction next_create_action;
    PFN_xrDestroyAction next_destroy_action;
    PFN_xrSuggestInteractionProfileBindings next_suggest_bindings;
    PFN_xrSyncActions next_sync_actions;
    PFN_xrGetActionStateFloat next_get_float;
    PFN_xrGetActionStateBoolean next_get_bool;
    PFN_xrApplyHapticFeedback next_apply_haptic;
    PFN_xrStopHapticFeedback next_stop_haptic;

    // Tracked paths and actions
    PathEntry paths[MAX_PATHS];
    int path_count;
    ActionEntry actions[MAX_ACTIONS];
    int action_count;

    // Left (0) and Right (1) hand telemetry & trigger state
    HandState hands[2];

    // UDP client socket to psvr2-triggersd
    int udp_fd;
    struct sockaddr_in udp_addr;
    uint64_t last_eval_ms;
} LayerState;

static LayerState g_state = {
    .lock = PTHREAD_MUTEX_INITIALIZER,
    .udp_fd = -1
};

static FILE *g_log_fp = NULL;

static uint64_t now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000ULL + (uint64_t)(ts.tv_nsec / 1000000ULL);
}

static void layer_log(const char *fmt, ...) {
    if (!g_log_fp) {
        g_log_fp = fopen("/tmp/psvr2-openxr-layer.log", "a");
        if (g_log_fp) {
            setvbuf(g_log_fp, NULL, _IOLBF, 0);
        }
    }
    if (!g_log_fp) return;

    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    struct tm tm_now;
    localtime_r(&ts.tv_sec, &tm_now);
    fprintf(g_log_fp, "[%02d:%02d:%02d.%03ld] ",
            tm_now.tm_hour, tm_now.tm_min, tm_now.tm_sec, ts.tv_nsec / 1000000L);

    va_list ap;
    va_start(ap, fmt);
    vfprintf(g_log_fp, fmt, ap);
    va_end(ap);
    fputc('\n', g_log_fp);
}

static bool contains_icase(const char *haystack, const char *needle) {
    if (!haystack || !needle || !*needle) return false;
    return strcasestr(haystack, needle) != NULL;
}

static int clamp_int(int v, int lo, int hi) {
    if (v < lo) return lo;
    if (v > hi) return hi;
    return v;
}

static void trim_inplace(char *s) {
    char *start = s;
    while (*start && isspace((unsigned char)*start)) start++;
    if (start != s) memmove(s, start, strlen(start) + 1);
    size_t len = strlen(s);
    while (len > 0 && isspace((unsigned char)s[len - 1])) {
        s[--len] = '\0';
    }
}

static LayerMode parse_mode(const char *val) {
    if (strcasecmp(val, "smart") == 0) return LAYER_MODE_SMART;
    if (strcasecmp(val, "haptic_only") == 0 || strcasecmp(val, "haptic") == 0) return LAYER_MODE_HAPTIC_ONLY;
    if (strcasecmp(val, "always_weapon") == 0 || strcasecmp(val, "weapon") == 0) return LAYER_MODE_ALWAYS_WEAPON;
    if (strcasecmp(val, "off") == 0 || strcasecmp(val, "disabled") == 0) return LAYER_MODE_OFF;
    return LAYER_MODE_SMART;
}

static const char *mode_name(LayerMode m) {
    switch (m) {
        case LAYER_MODE_SMART: return "smart";
        case LAYER_MODE_HAPTIC_ONLY: return "haptic_only";
        case LAYER_MODE_ALWAYS_WEAPON: return "always_weapon";
        case LAYER_MODE_OFF: return "off";
    }
    return "smart";
}

static void ensure_default_config(const char *dir_path, const char *cfg_path) {
    struct stat st;
    if (stat(cfg_path, &st) == 0) return;

    mkdir(dir_path, 0755);
    FILE *fp = fopen(cfg_path, "w");
    if (!fp) return;
    fprintf(fp,
        "# PSVR2 Sense Adaptive Triggers — Universal OpenXR API Layer Config\n"
        "#\n"
        "# Modes:\n"
        "#   smart         - Neutral for menus/objects; auto-arms firearm break after first shot,\n"
        "#                   switches to full-auto vibration on rapid fire, resets when grip is released.\n"
        "#   haptic_only   - Translates OpenXR haptic bursts directly into trigger vibration.\n"
        "#   always_weapon - Always keeps a crisp firearm trigger break on both hands.\n"
        "#   off           - Disables trigger output from the OpenXR layer.\n"
        "mode=smart\n"
        "udp_host=127.0.0.1\n"
        "udp_port=8766\n"
        "weapon_strength=6\n"
        "heavy_strength=8\n"
        "armed_timeout_ms=8000\n"
        "\n"
        "# Comma-separated app names to skip (e.g. games where you installed a dedicated native mod):\n"
        "# disable_apps=SUPERHOT VR\n"
        "disable_apps=\n"
        "\n"
        "# Optional per-game mode overrides (prefix with app.):\n"
        "# app.Pistol Whip=always_weapon\n"
    );
    fclose(fp);
}

static void load_config(LayerConfig *cfg, const char *app_name) {
    cfg->mode = LAYER_MODE_SMART;
    snprintf(cfg->udp_host, sizeof(cfg->udp_host), "127.0.0.1");
    cfg->udp_port = 8766;
    cfg->weapon_strength = 6;
    cfg->heavy_strength = 8;
    cfg->armed_timeout_ms = 8000;
    cfg->disable_apps[0] = '\0';

    const char *home = getenv("HOME");
    if (!home || !*home) return;

    char dir_path[512];
    char cfg_path[560];
    snprintf(dir_path, sizeof(dir_path), "%s/.config/psvr2-triggers", home);
    snprintf(cfg_path, sizeof(cfg_path), "%s/openxr-layer.conf", dir_path);

    ensure_default_config(dir_path, cfg_path);

    FILE *fp = fopen(cfg_path, "r");
    if (!fp) return;

    char line[512];
    while (fgets(line, sizeof(line), fp)) {
        trim_inplace(line);
        if (line[0] == '\0' || line[0] == '#') continue;
        char *eq = strchr(line, '=');
        if (!eq) continue;
        *eq = '\0';
        char *key = line;
        char *val = eq + 1;
        trim_inplace(key);
        trim_inplace(val);

        if (strcasecmp(key, "mode") == 0) {
            cfg->mode = parse_mode(val);
        } else if (strcasecmp(key, "udp_host") == 0 && *val) {
            snprintf(cfg->udp_host, sizeof(cfg->udp_host), "%s", val);
        } else if (strcasecmp(key, "udp_port") == 0) {
            cfg->udp_port = clamp_int(atoi(val), 1, 65535);
        } else if (strcasecmp(key, "weapon_strength") == 0) {
            cfg->weapon_strength = clamp_int(atoi(val), 1, 8);
        } else if (strcasecmp(key, "heavy_strength") == 0) {
            cfg->heavy_strength = clamp_int(atoi(val), 1, 8);
        } else if (strcasecmp(key, "armed_timeout_ms") == 0) {
            long ms = atol(val);
            if (ms < 500) ms = 500;
            if (ms > 60000) ms = 60000;
            cfg->armed_timeout_ms = (uint64_t)ms;
        } else if (strcasecmp(key, "disable_apps") == 0) {
            snprintf(cfg->disable_apps, sizeof(cfg->disable_apps), "%s", val);
        } else if (strncasecmp(key, "app.", 4) == 0 && app_name && *app_name) {
            const char *target = key + 4;
            if (contains_icase(app_name, target)) {
                cfg->mode = parse_mode(val);
                layer_log("Matched per-app override '%s' -> mode=%s", target, mode_name(cfg->mode));
            }
        }
    }
    fclose(fp);

    // Optional environment override for quick testing
    const char *env_mode = getenv("PSVR2_TRIGGERS_LAYER_MODE");
    if (env_mode && *env_mode) {
        cfg->mode = parse_mode(env_mode);
    }
}

static bool is_app_disabled(const char *disable_csv, const char *app_name) {
    if (!disable_csv || !*disable_csv || !app_name || !*app_name) return false;
    char buf[512];
    snprintf(buf, sizeof(buf), "%s", disable_csv);
    char *saveptr = NULL;
    for (char *tok = strtok_r(buf, ",", &saveptr); tok; tok = strtok_r(NULL, ",", &saveptr)) {
        trim_inplace(tok);
        if (*tok && contains_icase(app_name, tok)) {
            return true;
        }
    }
    return false;
}

static void udp_init_locked(void) {
    if (g_state.udp_fd >= 0) return;
    int fd = socket(AF_INET, SOCK_DGRAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    if (fd < 0) return;

    memset(&g_state.udp_addr, 0, sizeof(g_state.udp_addr));
    g_state.udp_addr.sin_family = AF_INET;
    g_state.udp_addr.sin_port = htons((uint16_t)g_state.cfg.udp_port);
    if (inet_pton(AF_INET, g_state.cfg.udp_host, &g_state.udp_addr.sin_addr) != 1) {
        inet_pton(AF_INET, "127.0.0.1", &g_state.udp_addr.sin_addr);
    }
    g_state.udp_fd = fd;
}

static void udp_send_raw_locked(const char *json) {
    if (g_state.udp_fd < 0) udp_init_locked();
    if (g_state.udp_fd < 0) return;
    sendto(g_state.udp_fd, json, strlen(json), MSG_DONTWAIT,
           (const struct sockaddr *)&g_state.udp_addr, sizeof(g_state.udp_addr));
}

static void udp_send_hand_locked(int hand_idx, const char *json, bool force) {
    if (hand_idx < 0 || hand_idx > 1) return;
    HandState *hs = &g_state.hands[hand_idx];
    if (!force && strcmp(hs->last_payload, json) == 0) {
        return;
    }
    snprintf(hs->last_payload, sizeof(hs->last_payload), "%s", json);
    udp_send_raw_locked(json);
    layer_log("UDP[%s] -> %s", hand_idx == 0 ? "left" : "right", json);
}

static void udp_reset_all_locked(void) {
    g_state.hands[0].last_payload[0] = '\0';
    g_state.hands[1].last_payload[0] = '\0';
    udp_send_raw_locked("{\"action\":\"reset\"}");
    layer_log("UDP[both] -> {\"action\":\"reset\"}");
}

static HandMask hand_from_path_str(const char *s) {
    if (!s) return HAND_UNKNOWN;
    if (contains_icase(s, "/user/hand/left")) return HAND_LEFT;
    if (contains_icase(s, "/user/hand/right")) return HAND_RIGHT;
    return HAND_UNKNOWN;
}

static uint32_t role_from_str(const char *s) {
    if (!s) return ROLE_NONE;
    uint32_t r = ROLE_NONE;
    if (contains_icase(s, "/input/trigger") || contains_icase(s, "trigger") ||
        contains_icase(s, "fire") || contains_icase(s, "shoot")) {
        r |= ROLE_TRIGGER;
    }
    if (contains_icase(s, "/input/squeeze") || contains_icase(s, "squeeze") ||
        contains_icase(s, "grip") || contains_icase(s, "grab")) {
        r |= ROLE_GRIP;
    }
    if (contains_icase(s, "/output/haptic") || contains_icase(s, "haptic") ||
        contains_icase(s, "vibrat") || contains_icase(s, "rumble")) {
        r |= ROLE_HAPTIC;
    }
    return r;
}

static PathEntry *find_path_locked(XrPath path) {
    if (path == XR_NULL_PATH) return NULL;
    for (int i = 0; i < g_state.path_count; i++) {
        if (g_state.paths[i].path == path) return &g_state.paths[i];
    }
    return NULL;
}

static void record_path_locked(XrPath path, const char *str) {
    if (path == XR_NULL_PATH || !str) return;
    PathEntry *existing = find_path_locked(path);
    if (existing) return;
    if (g_state.path_count >= MAX_PATHS) return;
    PathEntry *e = &g_state.paths[g_state.path_count++];
    e->path = path;
    snprintf(e->str, sizeof(e->str), "%s", str);
    e->hand = hand_from_path_str(str);
}

static ActionEntry *find_action_locked(XrAction action) {
    if (action == XR_NULL_HANDLE) return NULL;
    for (int i = 0; i < g_state.action_count; i++) {
        if (g_state.actions[i].action == action) return &g_state.actions[i];
    }
    return NULL;
}

static ActionEntry *upsert_action_locked(XrAction action, const char *name) {
    ActionEntry *e = find_action_locked(action);
    if (e) return e;
    if (g_state.action_count >= MAX_ACTIONS) return NULL;
    e = &g_state.actions[g_state.action_count++];
    memset(e, 0, sizeof(*e));
    e->action = action;
    if (name) {
        snprintf(e->name, sizeof(e->name), "%s", name);
        e->roles |= role_from_str(name);
        if (contains_icase(name, "left")) e->bound_hand |= HAND_LEFT;
        if (contains_icase(name, "right")) e->bound_hand |= HAND_RIGHT;
    }
    return e;
}

static HandMask resolve_hand_locked(ActionEntry *ae, XrPath subaction_path) {
    if (subaction_path != XR_NULL_PATH) {
        PathEntry *pe = find_path_locked(subaction_path);
        if (pe && pe->hand != HAND_UNKNOWN) return pe->hand;
    }
    if (ae && ae->bound_hand != HAND_UNKNOWN) {
        return ae->bound_hand;
    }
    return HAND_BOTH;
}

static void record_haptic_burst_locked(int hand_idx, float amp, float freq_hz, uint64_t dur_ms, uint64_t t_ms) {
    HandState *hs = &g_state.hands[hand_idx];

    // Ignore tiny hover ticks
    if (amp < 0.08f) return;

    hs->last_haptic_ms = t_ms;
    hs->last_haptic_amp = amp;
    hs->last_haptic_freq = freq_hz;
    hs->last_haptic_dur_ms = dur_ms;

    // Maintain sliding ring of recent bursts (ignore sub-25ms duplicates)
    bool distinct_burst = (hs->haptic_count == 0) ||
                          (t_ms - hs->haptic_times[hs->haptic_count - 1] >= 25);
    if (distinct_burst) {
        if (hs->haptic_count < HAPTIC_HISTORY_LEN) {
            hs->haptic_times[hs->haptic_count++] = t_ms;
        } else {
            memmove(&hs->haptic_times[0], &hs->haptic_times[1],
                    sizeof(uint64_t) * (HAPTIC_HISTORY_LEN - 1));
            hs->haptic_times[HAPTIC_HISTORY_LEN - 1] = t_ms;
        }
    }

    // Count bursts in the last 450 ms to detect rapid-fire / full-auto weapons
    int recent_bursts = 0;
    for (int i = 0; i < hs->haptic_count; i++) {
        if (t_ms - hs->haptic_times[i] <= 450) {
            recent_bursts++;
        }
    }

    if (g_state.cfg.mode == LAYER_MODE_HAPTIC_ONLY) {
        int vib_amp = clamp_int((int)lroundf(amp * 8.0f), 1, 8);
        int vib_freq = (freq_hz > 1.0f && freq_hz <= 255.0f) ? (int)lroundf(freq_hz) : 32;
        uint64_t hold = dur_ms > 120 ? dur_ms : 120;
        if (hold > 400) hold = 400;
        hs->auto_vib_until_ms = t_ms + hold;
        hs->auto_vib_amp = vib_amp;
        hs->auto_vib_freq = vib_freq;
        return;
    }

    if (g_state.cfg.mode != LAYER_MODE_SMART) return;

    // Smart heuristic:
    // A strong haptic impulse while pulling trigger (>= 0.12) OR while already armed
    // indicates firing a firearm (avoids false positives from UI hover or grabbing cups).
    bool trigger_pulled = hs->trigger_value >= 0.12f || hs->trigger_active;
    bool strong_kick = amp >= 0.22f;

    if (strong_kick && (trigger_pulled || hs->firearm_armed)) {
        hs->firearm_armed = true;
        hs->last_shot_ms = t_ms;
        if (hs->armed_since_ms == 0) hs->armed_since_ms = t_ms;

        // Heavy recoil impulse (>= 0.75, e.g., shotgun/sniper) escalates break force
        if (amp >= 0.75f) {
            hs->weapon_strength = g_state.cfg.heavy_strength;
        } else if (hs->weapon_strength < g_state.cfg.weapon_strength) {
            hs->weapon_strength = g_state.cfg.weapon_strength;
        }

        // Rapid bursts (>= 3 within 450 ms) or sustained vibration -> full-auto vibration
        if (recent_bursts >= 3 || (dur_ms >= 180 && amp >= 0.35f && trigger_pulled)) {
            hs->auto_vib_until_ms = t_ms + 220;
            hs->auto_vib_amp = clamp_int((int)lroundf(amp * 8.0f), 4, 8);
            hs->auto_vib_freq = (freq_hz >= 10.0f && freq_hz <= 80.0f) ? (int)lroundf(freq_hz) : 32;
        }
    }
}

static void evaluate_hands_locked(uint64_t t_ms) {
    if (g_state.disabled_for_app || g_state.cfg.mode == LAYER_MODE_OFF) return;

    // Limit evaluation cadence to ~50 Hz max
    if (t_ms - g_state.last_eval_ms < 20) return;
    g_state.last_eval_ms = t_ms;

    for (int i = 0; i < 2; i++) {
        HandState *hs = &g_state.hands[i];
        const char *hand_str = (i == 0) ? "left" : "right";
        char payload[256];

        if (g_state.cfg.mode == LAYER_MODE_ALWAYS_WEAPON) {
            snprintf(payload, sizeof(payload),
                     "{\"hand\":\"%s\",\"mode\":\"weapon\",\"start_position\":2,\"end_position\":5,\"strength\":%d}",
                     hand_str, g_state.cfg.weapon_strength);
            udp_send_hand_locked(i, payload, false);
            continue;
        }

        if (g_state.cfg.mode == LAYER_MODE_HAPTIC_ONLY) {
            if (t_ms < hs->auto_vib_until_ms) {
                snprintf(payload, sizeof(payload),
                         "{\"hand\":\"%s\",\"mode\":\"vibration\",\"position\":1,\"amplitude\":%d,\"frequency\":%d}",
                         hand_str, hs->auto_vib_amp, hs->auto_vib_freq);
            } else {
                snprintf(payload, sizeof(payload), "{\"hand\":\"%s\",\"mode\":\"off\"}", hand_str);
            }
            udp_send_hand_locked(i, payload, false);
            continue;
        }

        // LAYER_MODE_SMART
        // If the game reports grip and player just released grip (dropped weapon), disarm immediately!
        if (hs->grip_seen && hs->prev_grip_held && !hs->grip_held) {
            hs->firearm_armed = false;
            hs->armed_since_ms = 0;
            hs->weapon_strength = g_state.cfg.weapon_strength;
            hs->auto_vib_until_ms = 0;
        }
        hs->prev_grip_held = hs->grip_held;

        // For toggle-grip games (or when grip isn't held), disarm after idle combat timeout
        if (hs->firearm_armed && !hs->grip_held &&
            (t_ms - hs->last_shot_ms > g_state.cfg.armed_timeout_ms)) {
            hs->firearm_armed = false;
            hs->armed_since_ms = 0;
            hs->weapon_strength = g_state.cfg.weapon_strength;
        }

        if (t_ms < hs->auto_vib_until_ms) {
            snprintf(payload, sizeof(payload),
                     "{\"hand\":\"%s\",\"mode\":\"vibration\",\"position\":2,\"amplitude\":%d,\"frequency\":%d}",
                     hand_str, hs->auto_vib_amp, hs->auto_vib_freq);
        } else if (hs->firearm_armed) {
            int strength = hs->weapon_strength > 0 ? hs->weapon_strength : g_state.cfg.weapon_strength;
            int start_pos = (strength >= 8) ? 3 : 2;
            int end_pos = (strength >= 8) ? 7 : 5;
            snprintf(payload, sizeof(payload),
                     "{\"hand\":\"%s\",\"mode\":\"weapon\",\"start_position\":%d,\"end_position\":%d,\"strength\":%d}",
                     hand_str, start_pos, end_pos, strength);
        } else {
            snprintf(payload, sizeof(payload), "{\"hand\":\"%s\",\"mode\":\"off\"}", hand_str);
        }

        udp_send_hand_locked(i, payload, false);
    }
}

// -----------------------------------------------------------------------------
// Intercepted OpenXR functions
// -----------------------------------------------------------------------------

static XrResult XRAPI_CALL psvr2_xrStringToPath(
    XrInstance instance, const char *pathString, XrPath *path) {
    XrResult res = g_state.next_string_to_path(instance, pathString, path);
    if (XR_SUCCEEDED(res) && path && pathString) {
        pthread_mutex_lock(&g_state.lock);
        record_path_locked(*path, pathString);
        pthread_mutex_unlock(&g_state.lock);
    }
    return res;
}

static XrResult XRAPI_CALL psvr2_xrCreateAction(
    XrActionSet actionSet, const XrActionCreateInfo *createInfo, XrAction *action) {
    XrResult res = g_state.next_create_action(actionSet, createInfo, action);
    if (XR_SUCCEEDED(res) && action && createInfo) {
        pthread_mutex_lock(&g_state.lock);
        ActionEntry *ae = upsert_action_locked(*action, createInfo->actionName);
        if (ae) {
            if (createInfo->actionType == XR_ACTION_TYPE_VIBRATION_OUTPUT) {
                ae->roles |= ROLE_HAPTIC;
            }
            for (uint32_t i = 0; i < createInfo->countSubactionPaths; i++) {
                PathEntry *pe = find_path_locked(createInfo->subactionPaths[i]);
                if (pe && pe->hand != HAND_UNKNOWN) {
                    ae->bound_hand |= pe->hand;
                }
            }
        }
        pthread_mutex_unlock(&g_state.lock);
    }
    return res;
}

static XrResult XRAPI_CALL psvr2_xrDestroyAction(XrAction action) {
    pthread_mutex_lock(&g_state.lock);
    for (int i = 0; i < g_state.action_count; i++) {
        if (g_state.actions[i].action == action) {
            g_state.actions[i] = g_state.actions[g_state.action_count - 1];
            g_state.action_count--;
            break;
        }
    }
    pthread_mutex_unlock(&g_state.lock);
    return g_state.next_destroy_action(action);
}

static XrResult XRAPI_CALL psvr2_xrSuggestInteractionProfileBindings(
    XrInstance instance, const XrInteractionProfileSuggestedBinding *suggestedBindings) {
    if (suggestedBindings && suggestedBindings->suggestedBindings) {
        pthread_mutex_lock(&g_state.lock);
        for (uint32_t i = 0; i < suggestedBindings->countSuggestedBindings; i++) {
            const XrActionSuggestedBinding *b = &suggestedBindings->suggestedBindings[i];
            PathEntry *pe = find_path_locked(b->binding);
            if (!pe) continue;
            ActionEntry *ae = upsert_action_locked(b->action, NULL);
            if (!ae) continue;
            uint32_t role = role_from_str(pe->str);
            if (role != ROLE_NONE) {
                ae->roles |= role;
                if (pe->hand != HAND_UNKNOWN) {
                    ae->bound_hand |= pe->hand;
                }
                layer_log("Bound action '%s' <- %s (roles=0x%x, hand=%d)",
                          ae->name, pe->str, ae->roles, ae->bound_hand);
            }
        }
        pthread_mutex_unlock(&g_state.lock);
    }
    return g_state.next_suggest_bindings(instance, suggestedBindings);
}

static XrResult XRAPI_CALL psvr2_xrGetActionStateFloat(
    XrSession session, const XrActionStateGetInfo *getInfo, XrActionStateFloat *state) {
    XrResult res = g_state.next_get_float(session, getInfo, state);
    if (XR_SUCCEEDED(res) && getInfo && state && state->isActive) {
        pthread_mutex_lock(&g_state.lock);
        ActionEntry *ae = find_action_locked(getInfo->action);
        if (ae && (ae->roles & (ROLE_TRIGGER | ROLE_GRIP))) {
            HandMask hm = resolve_hand_locked(ae, getInfo->subactionPath);
            for (int i = 0; i < 2; i++) {
                if ((i == 0 && (hm & HAND_LEFT)) || (i == 1 && (hm & HAND_RIGHT))) {
                    if (ae->roles & ROLE_TRIGGER) {
                        g_state.hands[i].trigger_value = state->currentState;
                        g_state.hands[i].trigger_active = state->currentState >= 0.15f;
                    }
                    if (ae->roles & ROLE_GRIP) {
                        g_state.hands[i].grip_seen = true;
                        g_state.hands[i].grip_held = state->currentState >= 0.55f;
                    }
                }
            }
        }
        pthread_mutex_unlock(&g_state.lock);
    }
    return res;
}

static XrResult XRAPI_CALL psvr2_xrGetActionStateBoolean(
    XrSession session, const XrActionStateGetInfo *getInfo, XrActionStateBoolean *state) {
    XrResult res = g_state.next_get_bool(session, getInfo, state);
    if (XR_SUCCEEDED(res) && getInfo && state && state->isActive) {
        pthread_mutex_lock(&g_state.lock);
        ActionEntry *ae = find_action_locked(getInfo->action);
        if (ae && (ae->roles & (ROLE_TRIGGER | ROLE_GRIP))) {
            HandMask hm = resolve_hand_locked(ae, getInfo->subactionPath);
            for (int i = 0; i < 2; i++) {
                if ((i == 0 && (hm & HAND_LEFT)) || (i == 1 && (hm & HAND_RIGHT))) {
                    if (ae->roles & ROLE_TRIGGER) {
                        g_state.hands[i].trigger_active = (state->currentState == XR_TRUE);
                        if (state->currentState == XR_TRUE && g_state.hands[i].trigger_value < 0.8f) {
                            g_state.hands[i].trigger_value = 1.0f;
                        }
                    }
                    if (ae->roles & ROLE_GRIP) {
                        g_state.hands[i].grip_seen = true;
                        g_state.hands[i].grip_held = (state->currentState == XR_TRUE);
                    }
                }
            }
        }
        pthread_mutex_unlock(&g_state.lock);
    }
    return res;
}

static XrResult XRAPI_CALL psvr2_xrApplyHapticFeedback(
    XrSession session, const XrHapticActionInfo *hapticActionInfo, const XrHapticBaseHeader *hapticFeedback) {
    if (hapticActionInfo && hapticFeedback && hapticFeedback->type == XR_TYPE_HAPTIC_VIBRATION) {
        const XrHapticVibration *vib = (const XrHapticVibration *)hapticFeedback;
        uint64_t t_ms = now_ms();
        uint64_t dur_ms = (vib->duration > 0) ? (uint64_t)(vib->duration / 1000000LL) : 50;

        pthread_mutex_lock(&g_state.lock);
        if (!g_state.disabled_for_app && g_state.cfg.mode != LAYER_MODE_OFF) {
            ActionEntry *ae = find_action_locked(hapticActionInfo->action);
            HandMask hm = resolve_hand_locked(ae, hapticActionInfo->subactionPath);
            if (hm & HAND_LEFT) record_haptic_burst_locked(0, vib->amplitude, vib->frequency, dur_ms, t_ms);
            if (hm & HAND_RIGHT) record_haptic_burst_locked(1, vib->amplitude, vib->frequency, dur_ms, t_ms);
            evaluate_hands_locked(t_ms);
        }
        pthread_mutex_unlock(&g_state.lock);
    }
    return g_state.next_apply_haptic(session, hapticActionInfo, hapticFeedback);
}

static XrResult XRAPI_CALL psvr2_xrStopHapticFeedback(
    XrSession session, const XrHapticActionInfo *hapticActionInfo) {
    if (hapticActionInfo) {
        pthread_mutex_lock(&g_state.lock);
        ActionEntry *ae = find_action_locked(hapticActionInfo->action);
        HandMask hm = resolve_hand_locked(ae, hapticActionInfo->subactionPath);
        if (hm & HAND_LEFT) g_state.hands[0].auto_vib_until_ms = 0;
        if (hm & HAND_RIGHT) g_state.hands[1].auto_vib_until_ms = 0;
        pthread_mutex_unlock(&g_state.lock);
    }
    return g_state.next_stop_haptic(session, hapticActionInfo);
}

static XrResult XRAPI_CALL psvr2_xrSyncActions(
    XrSession session, const XrActionsSyncInfo *syncInfo) {
    XrResult res = g_state.next_sync_actions(session, syncInfo);
    if (XR_SUCCEEDED(res)) {
        uint64_t t_ms = now_ms();
        pthread_mutex_lock(&g_state.lock);
        evaluate_hands_locked(t_ms);
        pthread_mutex_unlock(&g_state.lock);
    }
    return res;
}

static XrResult XRAPI_CALL psvr2_xrDestroySession(XrSession session) {
    pthread_mutex_lock(&g_state.lock);
    if (!g_state.disabled_for_app) {
        udp_reset_all_locked();
    }
    pthread_mutex_unlock(&g_state.lock);
    return g_state.next_destroy_session(session);
}

static XrResult XRAPI_CALL psvr2_xrDestroyInstance(XrInstance instance) {
    PFN_xrDestroyInstance next_destroy = NULL;
    pthread_mutex_lock(&g_state.lock);
    if (!g_state.disabled_for_app) {
        udp_reset_all_locked();
    }
    next_destroy = g_state.next_destroy_instance;
    if (g_state.udp_fd >= 0) {
        close(g_state.udp_fd);
        g_state.udp_fd = -1;
    }
    g_state.initialized = false;
    g_state.instance = XR_NULL_HANDLE;
    layer_log("Instance destroyed for app '%s'", g_state.app_name);
    pthread_mutex_unlock(&g_state.lock);

    if (next_destroy) return next_destroy(instance);
    return XR_SUCCESS;
}

// -----------------------------------------------------------------------------
// OpenXR Loader Negotiation & Dispatch
// -----------------------------------------------------------------------------

static XrResult XRAPI_CALL psvr2_xrGetInstanceProcAddr(
    XrInstance instance, const char *name, PFN_xrVoidFunction *function) {
    if (!name || !function) return XR_ERROR_VALIDATION_FAILURE;

    if (strcmp(name, "xrGetInstanceProcAddr") == 0) {
        *function = (PFN_xrVoidFunction)psvr2_xrGetInstanceProcAddr;
        return XR_SUCCESS;
    }

    if (!g_state.next_gipa) return XR_ERROR_FUNCTION_UNSUPPORTED;

    XrResult res = g_state.next_gipa(instance, name, function);
    if (XR_FAILED(res) || *function == NULL) return res;

    if (strcmp(name, "xrDestroyInstance") == 0 && g_state.next_destroy_instance)
        *function = (PFN_xrVoidFunction)psvr2_xrDestroyInstance;
    else if (strcmp(name, "xrDestroySession") == 0 && g_state.next_destroy_session)
        *function = (PFN_xrVoidFunction)psvr2_xrDestroySession;
    else if (strcmp(name, "xrStringToPath") == 0 && g_state.next_string_to_path)
        *function = (PFN_xrVoidFunction)psvr2_xrStringToPath;
    else if (strcmp(name, "xrCreateAction") == 0 && g_state.next_create_action)
        *function = (PFN_xrVoidFunction)psvr2_xrCreateAction;
    else if (strcmp(name, "xrDestroyAction") == 0 && g_state.next_destroy_action)
        *function = (PFN_xrVoidFunction)psvr2_xrDestroyAction;
    else if (strcmp(name, "xrSuggestInteractionProfileBindings") == 0 && g_state.next_suggest_bindings)
        *function = (PFN_xrVoidFunction)psvr2_xrSuggestInteractionProfileBindings;
    else if (strcmp(name, "xrSyncActions") == 0 && g_state.next_sync_actions)
        *function = (PFN_xrVoidFunction)psvr2_xrSyncActions;
    else if (strcmp(name, "xrGetActionStateFloat") == 0 && g_state.next_get_float)
        *function = (PFN_xrVoidFunction)psvr2_xrGetActionStateFloat;
    else if (strcmp(name, "xrGetActionStateBoolean") == 0 && g_state.next_get_bool)
        *function = (PFN_xrVoidFunction)psvr2_xrGetActionStateBoolean;
    else if (strcmp(name, "xrApplyHapticFeedback") == 0 && g_state.next_apply_haptic)
        *function = (PFN_xrVoidFunction)psvr2_xrApplyHapticFeedback;
    else if (strcmp(name, "xrStopHapticFeedback") == 0 && g_state.next_stop_haptic)
        *function = (PFN_xrVoidFunction)psvr2_xrStopHapticFeedback;

    return XR_SUCCESS;
}

static XrResult XRAPI_CALL psvr2_xrCreateApiLayerInstance(
    const XrInstanceCreateInfo *info,
    const XrApiLayerCreateInfo *apiLayerInfo,
    XrInstance *instance) {
    if (!apiLayerInfo ||
        apiLayerInfo->structType != XR_LOADER_INTERFACE_STRUCT_API_LAYER_CREATE_INFO ||
        apiLayerInfo->structVersion != XR_API_LAYER_CREATE_INFO_STRUCT_VERSION ||
        apiLayerInfo->structSize != sizeof(XrApiLayerCreateInfo) ||
        !apiLayerInfo->nextInfo ||
        apiLayerInfo->nextInfo->structType != XR_LOADER_INTERFACE_STRUCT_API_LAYER_NEXT_INFO ||
        apiLayerInfo->nextInfo->structVersion != XR_API_LAYER_NEXT_INFO_STRUCT_VERSION ||
        apiLayerInfo->nextInfo->structSize != sizeof(XrApiLayerNextInfo) ||
        !apiLayerInfo->nextInfo->nextCreateApiLayerInstance ||
        !apiLayerInfo->nextInfo->nextGetInstanceProcAddr) {
        return XR_ERROR_INITIALIZATION_FAILED;
    }

    XrApiLayerCreateInfo next_layer_info = *apiLayerInfo;
    next_layer_info.nextInfo = apiLayerInfo->nextInfo->next;

    PFN_xrCreateApiLayerInstance next_create = apiLayerInfo->nextInfo->nextCreateApiLayerInstance;
    PFN_xrGetInstanceProcAddr next_gipa = apiLayerInfo->nextInfo->nextGetInstanceProcAddr;

    XrResult res = next_create(info, &next_layer_info, instance);
    if (XR_FAILED(res)) return res;

    pthread_mutex_lock(&g_state.lock);
    g_state.instance = *instance;
    g_state.next_gipa = next_gipa;
    g_state.path_count = 0;
    g_state.action_count = 0;
    memset(g_state.hands, 0, sizeof(g_state.hands));

    if (info) {
        snprintf(g_state.app_name, sizeof(g_state.app_name), "%s", info->applicationInfo.applicationName);
        snprintf(g_state.engine_name, sizeof(g_state.engine_name), "%s", info->applicationInfo.engineName);
    } else {
        g_state.app_name[0] = '\0';
        g_state.engine_name[0] = '\0';
    }

    load_config(&g_state.cfg, g_state.app_name);
    g_state.disabled_for_app = is_app_disabled(g_state.cfg.disable_apps, g_state.app_name);
    g_state.hands[0].weapon_strength = g_state.cfg.weapon_strength;
    g_state.hands[1].weapon_strength = g_state.cfg.weapon_strength;

    next_gipa(*instance, "xrDestroyInstance", (PFN_xrVoidFunction *)&g_state.next_destroy_instance);
    next_gipa(*instance, "xrDestroySession", (PFN_xrVoidFunction *)&g_state.next_destroy_session);
    next_gipa(*instance, "xrStringToPath", (PFN_xrVoidFunction *)&g_state.next_string_to_path);
    next_gipa(*instance, "xrCreateAction", (PFN_xrVoidFunction *)&g_state.next_create_action);
    next_gipa(*instance, "xrDestroyAction", (PFN_xrVoidFunction *)&g_state.next_destroy_action);
    next_gipa(*instance, "xrSuggestInteractionProfileBindings", (PFN_xrVoidFunction *)&g_state.next_suggest_bindings);
    next_gipa(*instance, "xrSyncActions", (PFN_xrVoidFunction *)&g_state.next_sync_actions);
    next_gipa(*instance, "xrGetActionStateFloat", (PFN_xrVoidFunction *)&g_state.next_get_float);
    next_gipa(*instance, "xrGetActionStateBoolean", (PFN_xrVoidFunction *)&g_state.next_get_bool);
    next_gipa(*instance, "xrApplyHapticFeedback", (PFN_xrVoidFunction *)&g_state.next_apply_haptic);
    next_gipa(*instance, "xrStopHapticFeedback", (PFN_xrVoidFunction *)&g_state.next_stop_haptic);

    g_state.initialized = true;
    layer_log("Initialized %s for app='%s' engine='%s' mode=%s disabled=%s udp=%s:%d",
              LAYER_NAME, g_state.app_name, g_state.engine_name,
              mode_name(g_state.cfg.mode),
              g_state.disabled_for_app ? "yes" : "no",
              g_state.cfg.udp_host, g_state.cfg.udp_port);

    if (!g_state.disabled_for_app && g_state.cfg.mode != LAYER_MODE_OFF) {
        udp_init_locked();
        udp_reset_all_locked();
    }
    pthread_mutex_unlock(&g_state.lock);

    return XR_SUCCESS;
}

__attribute__((visibility("default")))
XRAPI_ATTR XrResult XRAPI_CALL xrNegotiateLoaderApiLayerInterface(
    const XrNegotiateLoaderInfo *loaderInfo,
    const char *layerName,
    XrNegotiateApiLayerRequest *apiLayerRequest) {
    if (!loaderInfo || !apiLayerRequest) return XR_ERROR_INITIALIZATION_FAILED;

    if (loaderInfo->structType != XR_LOADER_INTERFACE_STRUCT_LOADER_INFO ||
        loaderInfo->structVersion != XR_LOADER_INFO_STRUCT_VERSION ||
        loaderInfo->structSize != sizeof(XrNegotiateLoaderInfo)) {
        return XR_ERROR_INITIALIZATION_FAILED;
    }

    if (apiLayerRequest->structType != XR_LOADER_INTERFACE_STRUCT_API_LAYER_REQUEST ||
        apiLayerRequest->structVersion != XR_API_LAYER_INFO_STRUCT_VERSION ||
        apiLayerRequest->structSize != sizeof(XrNegotiateApiLayerRequest)) {
        return XR_ERROR_INITIALIZATION_FAILED;
    }

    if (loaderInfo->minInterfaceVersion > XR_CURRENT_LOADER_API_LAYER_VERSION ||
        loaderInfo->maxInterfaceVersion < XR_CURRENT_LOADER_API_LAYER_VERSION) {
        return XR_ERROR_INITIALIZATION_FAILED;
    }

    (void)layerName;

    XrVersion api_ver = XR_CURRENT_API_VERSION;
    if (api_ver > loaderInfo->maxApiVersion) api_ver = loaderInfo->maxApiVersion;
    if (api_ver < loaderInfo->minApiVersion) api_ver = loaderInfo->minApiVersion;

    apiLayerRequest->layerInterfaceVersion = XR_CURRENT_LOADER_API_LAYER_VERSION;
    apiLayerRequest->layerApiVersion = api_ver;
    apiLayerRequest->getInstanceProcAddr = psvr2_xrGetInstanceProcAddr;
    apiLayerRequest->createApiLayerInstance = psvr2_xrCreateApiLayerInstance;

    return XR_SUCCESS;
}
