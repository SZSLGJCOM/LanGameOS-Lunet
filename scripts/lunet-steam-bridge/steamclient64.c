/*
 * lunet-steamclient64.dll — Clean-room Windows x64 PE Steamworks bridge DLL for Lunet.
 *
 * Loaded by Windows games' untouched steam_api64.dll via HKCU\Software\Valve\Steam\ActiveProcess
 * (SteamClientDll64 = C:\Program Files (x86)\Steam\steamclient64.dll).
 *
 * Marshals MSVC x64 Steamworks C++ vtables & callbacks over an authenticated loopback TCP
 * channel to lunet-steam-bridge (native AArch64 Linux daemon), which delegates every call to
 * the user's own logged-in official /opt/steam/linuxarm64/steamclient.so.
 *
 * Strictly clean-room: zero Valve proprietary code, zero DRM bypasses. If the official ARM64
 * Steam client is not running/logged in or does not own an app, calls honestly return failure.
 */
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "protocol.h"
#include "online.h"

typedef int32_t HSteamPipe;
typedef int32_t HSteamUser;
typedef uint64_t SteamAPICall_t;

#pragma pack(push, 8)
typedef struct {
    HSteamUser m_hSteamUser;
    int32_t m_iCallback;
    uint8_t *m_pubParam;
    int32_t m_cubParam;
} WinCallbackMsg_t;
#pragma pack(pop)

/* ---------- Global RPC client state ---------- */

static CRITICAL_SECTION g_lock;
static bool g_lock_init = false;
static SOCKET g_sock = INVALID_SOCKET;
static bool g_wsa_ok = false;

static uint8_t *g_tx_buf = NULL;
static uint32_t g_tx_cap = 0;
static uint8_t *g_rx_buf = NULL;
static uint32_t g_rx_cap = 0;

/* Per-pipe last callback buffer kept alive until Steam_FreeLastCallback */
static uint8_t g_cb_buf[262144 + 64];

/* Rotating string pool for `const char*` returns */
#define STR_POOL_SLOTS 32
#define STR_POOL_LEN LSB_VALUE_CAP
static char g_str_pool[STR_POOL_SLOTS][STR_POOL_LEN];
static uint32_t g_str_idx = 0;

static const char *pool_dup(const char *s) {
    char *dst = g_str_pool[g_str_idx++ & (STR_POOL_SLOTS - 1)];
    if (!s) { dst[0] = '\0'; return dst; }
    size_t n = strlen(s);
    if (n >= STR_POOL_LEN) n = STR_POOL_LEN - 1;
    memcpy(dst, s, n);
    dst[n] = '\0';
    return dst;
}

/* Convert Linux absolute path `/a/b` to Wine `Z:\a\b`. */
static void linux_to_win_path(const char *in, char *out, uint32_t cap) {
    if (!cap) return;
    if (!in || !*in) { out[0] = '\0'; return; }
    uint32_t o = 0;
    if (in[0] == '/') {
        if (o + 2 < cap) { out[o++] = 'Z'; out[o++] = ':'; }
    }
    for (const char *p = in; *p && o + 1 < cap; p++) {
        out[o++] = (*p == '/') ? '\\' : *p;
    }
    out[o] = '\0';
}

static int send_all(SOCKET s, const void *buf, uint32_t len) {
    const char *p = (const char *)buf;
    uint32_t off = 0;
    while (off < len) {
        int n = send(s, p + off, (int)(len - off), 0);
        if (n <= 0) return -1;
        off += (uint32_t)n;
    }
    return 0;
}

static int recv_all(SOCKET s, void *buf, uint32_t len) {
    char *p = (char *)buf;
    uint32_t off = 0;
    while (off < len) {
        int n = recv(s, p + off, (int)(len - off), 0);
        if (n <= 0) return -1;
        off += (uint32_t)n;
    }
    return 0;
}

static void close_bridge_locked(void) {
    if (g_sock != INVALID_SOCKET) {
        closesocket(g_sock);
        g_sock = INVALID_SOCKET;
    }
}

static bool ensure_connected_locked(void) {
    if (g_sock != INVALID_SOCKET) return true;
    const char *port_s = getenv("LUNET_STEAM_BRIDGE_PORT");
    const char *tok = getenv("LUNET_STEAM_BRIDGE_TOKEN");
    if (!port_s || !*port_s || !tok || strlen(tok) != LSB_TOKEN_HEX_LEN) return false;
    int port = atoi(port_s);
    if (port <= 0 || port > 65535) return false;

    if (!g_wsa_ok) {
        WSADATA wsa;
        if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0) return false;
        g_wsa_ok = true;
    }

    SOCKET s = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (s == INVALID_SOCKET) return false;
    int one = 1;
    setsockopt(s, IPPROTO_TCP, TCP_NODELAY, (const char *)&one, sizeof(one));

    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons((uint16_t)port);
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);

    if (connect(s, (struct sockaddr *)&addr, sizeof(addr)) != 0) {
        closesocket(s);
        return false;
    }

    LsbHeader ah = { LSB_MAGIC, LSB_OP_AUTH, LSB_TOKEN_HEX_LEN };
    LsbHeader rh;
    uint8_t ok = 0;
    if (send_all(s, &ah, sizeof(ah)) != 0 ||
        send_all(s, tok, LSB_TOKEN_HEX_LEN) != 0 ||
        recv_all(s, &rh, sizeof(rh)) != 0 ||
        rh.magic != LSB_MAGIC || rh.payload_len != 1 ||
        recv_all(s, &ok, 1) != 0 || ok != 1) {
        closesocket(s);
        return false;
    }

    g_sock = s;
    return true;
}

static bool rpc_locked(uint32_t op, const void *req, uint32_t req_len, LsbBuf *out_rep) {
    if (!ensure_connected_locked()) return false;
    LsbHeader h = { LSB_MAGIC, op, req_len };
    if (send_all(g_sock, &h, sizeof(h)) != 0 ||
        (req_len && send_all(g_sock, req, req_len) != 0)) {
        close_bridge_locked();
        return false;
    }
    LsbHeader rh;
    if (recv_all(g_sock, &rh, sizeof(rh)) != 0 ||
        rh.magic != LSB_MAGIC || rh.op != op || rh.payload_len > LSB_MAX_PAYLOAD) {
        close_bridge_locked();
        return false;
    }
    if (rh.payload_len > g_rx_cap) {
        uint32_t ncap = rh.payload_len < 65536u ? 65536u : rh.payload_len;
        uint8_t *nb = (uint8_t *)realloc(g_rx_buf, ncap);
        if (!nb) { close_bridge_locked(); return false; }
        g_rx_buf = nb;
        g_rx_cap = ncap;
    }
    if (rh.payload_len && recv_all(g_sock, g_rx_buf, rh.payload_len) != 0) {
        close_bridge_locked();
        return false;
    }
    lsb_r_init(out_rep, g_rx_buf, rh.payload_len);
    return true;
}

static uint8_t *tx_ensure_locked(uint32_t need) {
    if (need > g_tx_cap) {
        uint32_t ncap = need < 65536u ? 65536u : need;
        uint8_t *nb = (uint8_t *)realloc(g_tx_buf, ncap);
        if (!nb) return NULL;
        g_tx_buf = nb;
        g_tx_cap = ncap;
    }
    return g_tx_buf;
}

#include "callbacks.h"

/* ---------- Interface object pool ---------- */

typedef struct {
    const void *vtbl;
    HSteamPipe pipe;
    HSteamUser user;
} SteamObj;

#define OBJ_POOL_MAX 256
static SteamObj g_objs[OBJ_POOL_MAX];
static uint32_t g_obj_count = 0;

static void *alloc_obj_locked(const void *vtbl, HSteamPipe pipe, HSteamUser user) {
    for (uint32_t i = 0; i < g_obj_count; i++) {
        if (g_objs[i].vtbl == vtbl && g_objs[i].pipe == pipe && g_objs[i].user == user) {
            return &g_objs[i];
        }
    }
    if (g_obj_count < OBJ_POOL_MAX) {
        SteamObj *o = &g_objs[g_obj_count++];
        o->vtbl = vtbl;
        o->pipe = pipe;
        o->user = user;
        return o;
    }
    /* Reuse last slot if exhausted */
    SteamObj *o = &g_objs[OBJ_POOL_MAX - 1];
    o->vtbl = vtbl;
    o->pipe = pipe;
    o->user = user;
    return o;
}

/* ---------- Generic safe stub methods ---------- */

static uint64_t stub_ret_zero(void *self) { (void)self; return 0; }
static uint64_t *stub_ret_steamid_zero(void *self, uint64_t *out) {
    (void)self;
    if (out) *out = 0;
    return out;
}
static void *stub_ret_analog_zero(void *self, void *out) {
    (void)self;
    if (out) memset(out, 0, 16);
    return out;
}
static const char *stub_ret_empty_str(void *self) { (void)self; return ""; }

/* 128-slot generic stub vtable returning 0 */
static void *g_stub_vtbl[128];
static void *g_mm_vtbl[64];
static void *g_input_vtbl[64];
static void *g_controller_vtbl[48];
static void *g_remoteplay_vtbl[32];
static void *g_gameserver_vtbl[64];

#include "online_client.h"

/* ---------- ISteamUser (021 & 023) ---------- */

static HSteamUser User_GetHSteamUser(void *self) {
    return ((SteamObj *)self)->user;
}

static bool User_BLoggedOn(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    bool r = rpc_locked(LSB_OP_USER_B_LOGGED_ON, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return r;
}

/* MSVC x64 HIDDEN_RET_RDX: CSteamID GetSteamID() */
static uint64_t *User_GetSteamID(void *self, uint64_t *out) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    uint64_t sid = 0;
    if (rpc_locked(LSB_OP_USER_GET_STEAM_ID, req, wb.pos, &rb)) sid = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    if (out) *out = sid;
    return out;
}

static bool User_GetUserDataFolder(void *self, char *buf, int cubBuf) {
    SteamObj *o = (SteamObj *)self;
    if (!buf || cubBuf <= 0) return false;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    bool ok = false;
    char lpath[1024]; lpath[0] = 0;
    if (rpc_locked(LSB_OP_USER_GET_DATA_FOLDER, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        lsb_r_str(&rb, lpath, sizeof(lpath));
    }
    LeaveCriticalSection(&g_lock);
    if (ok) linux_to_win_path(lpath, buf, (uint32_t)cubBuf);
    else buf[0] = '\0';
    return ok;
}

static uint32_t User_GetAuthSessionTicket(void *self, void *pTicket, int cbMax,
                                          uint32_t *pcbTicket, const void *pIdentity) {
    (void)pIdentity;
    SteamObj *o = (SteamObj *)self;
    if (pcbTicket) *pcbTicket = 0;
    if (!pTicket || cbMax <= 0) return 0;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u32(&wb, (uint32_t)cbMax);
    uint32_t h = 0;
    if (rpc_locked(LSB_OP_USER_GET_AUTH_TICKET, req, wb.pos, &rb)) {
        h = lsb_r_u32(&rb);
        uint32_t len = lsb_r_u32(&rb);
        if (len > (uint32_t)cbMax) len = (uint32_t)cbMax;
        if (len) lsb_r_bytes(&rb, pTicket, len);
        if (pcbTicket) *pcbTicket = len;
    }
    LeaveCriticalSection(&g_lock);
    return h;
}

static void User_CancelAuthTicket(void *self, uint32_t h) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u32(&wb, h);
    (void)rpc_locked(LSB_OP_USER_CANCEL_AUTH_TICKET, req, wb.pos, &rb);
    LeaveCriticalSection(&g_lock);
}

static int User_HasLicenseForApp(void *self, uint64_t sid, uint32_t app) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[20]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    lsb_w_u64(&wb, sid); lsb_w_u32(&wb, app);
    int r = 2;
    if (rpc_locked(LSB_OP_USER_HAS_LICENSE, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static bool User_BIsBehindNAT(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    bool r = rpc_locked(LSB_OP_USER_BEHIND_NAT, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return r;
}

static int User_GetGameBadgeLevel(void *self, int series, bool foil) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    lsb_w_i32(&wb, series); lsb_w_u8(&wb, foil ? 1 : 0);
    int r = 0;
    if (rpc_locked(LSB_OP_USER_GET_GAME_BADGE_LEVEL, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static int User_GetPlayerSteamLevel(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    int r = 0;
    if (rpc_locked(LSB_OP_USER_GET_STEAM_LEVEL, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static void *g_user023_vtbl[40];
static void *g_user021_vtbl[40];

/* ---------- ISteamApps (008) ---------- */

static bool apps_bool_op(void *self, uint32_t op) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    bool r = rpc_locked(op, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return r;
}

static bool apps_bool_u32_op(void *self, uint32_t op, uint32_t v) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u32(&wb, v);
    bool r = rpc_locked(op, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return r;
}

static const char *apps_str_op(void *self, uint32_t op) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    char tmp[1024]; tmp[0] = 0;
    if (rpc_locked(op, req, wb.pos, &rb)) lsb_r_str(&rb, tmp, sizeof(tmp));
    const char *res = pool_dup(tmp);
    LeaveCriticalSection(&g_lock);
    return res;
}

static bool Apps_BIsSubscribed(void *s) { return apps_bool_op(s, LSB_OP_APPS_B_IS_SUBSCRIBED); }
static bool Apps_BIsLowViolence(void *s) { return apps_bool_op(s, LSB_OP_APPS_B_IS_LOW_VIOLENCE); }
static bool Apps_BIsCybercafe(void *s) { return apps_bool_op(s, LSB_OP_APPS_B_IS_CYBERCAFE); }
static bool Apps_BIsVACBanned(void *s) { return apps_bool_op(s, LSB_OP_APPS_B_IS_VAC_BANNED); }
static const char *Apps_GetCurrentGameLanguage(void *s) { return apps_str_op(s, LSB_OP_APPS_GET_CURRENT_LANG); }
static const char *Apps_GetAvailableGameLanguages(void *s) { return apps_str_op(s, LSB_OP_APPS_GET_AVAIL_LANGS); }
static bool Apps_BIsSubscribedApp(void *s, uint32_t a) { return apps_bool_u32_op(s, LSB_OP_APPS_B_IS_SUBSCRIBED_APP, a); }
static bool Apps_BIsDlcInstalled(void *s, uint32_t a) { return apps_bool_u32_op(s, LSB_OP_APPS_B_IS_DLC_INSTALLED, a); }
static bool Apps_BIsAppInstalled(void *s, uint32_t a) { return apps_bool_u32_op(s, LSB_OP_APPS_B_IS_APP_INSTALLED, a); }
static bool Apps_BIsFreeWeekend(void *s) { return apps_bool_op(s, LSB_OP_APPS_B_IS_FREE_WEEKEND); }
static bool Apps_BIsFamilySharing(void *s) { return apps_bool_op(s, LSB_OP_APPS_B_IS_FAMILY_SHARING); }

static uint32_t Apps_GetEarliestPurchaseUnixTime(void *self, uint32_t app) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u32(&wb, app);
    uint32_t r = 0;
    if (rpc_locked(LSB_OP_APPS_GET_EARLIEST_PURCHASE, req, wb.pos, &rb)) r = lsb_r_u32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static int Apps_GetDLCCount(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    int r = 0;
    if (rpc_locked(LSB_OP_APPS_GET_DLC_COUNT, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static bool Apps_BGetDLCDataByIndex(void *self, int idx, uint32_t *pAppID, bool *pbAvail,
                                    char *pchName, int cchMax) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_i32(&wb, idx);
    bool ok = false;
    if (rpc_locked(LSB_OP_APPS_B_GET_DLC_BY_INDEX, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        uint32_t aid = lsb_r_u32(&rb);
        bool av = lsb_r_u8(&rb) != 0;
        char nm[512]; lsb_r_str(&rb, nm, sizeof(nm));
        if (pAppID) *pAppID = aid;
        if (pbAvail) *pbAvail = av;
        if (pchName && cchMax > 0) {
            size_t n = strlen(nm);
            if (n >= (size_t)cchMax) n = (size_t)cchMax - 1;
            memcpy(pchName, nm, n); pchName[n] = '\0';
        }
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool Apps_GetCurrentBetaName(void *self, char *pchName, int cchMax) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    bool ok = false;
    if (rpc_locked(LSB_OP_APPS_GET_CURRENT_BETA, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        char nm[256]; lsb_r_str(&rb, nm, sizeof(nm));
        if (pchName && cchMax > 0) {
            size_t n = strlen(nm);
            if (n >= (size_t)cchMax) n = (size_t)cchMax - 1;
            memcpy(pchName, nm, n); pchName[n] = '\0';
        }
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static uint32_t Apps_GetAppInstallDir(void *self, uint32_t app, char *pchFolder, uint32_t cchMax) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u32(&wb, app);
    char lpath[1024]; lpath[0] = 0;
    uint32_t len = 0;
    if (rpc_locked(LSB_OP_APPS_GET_INSTALL_DIR, req, wb.pos, &rb)) {
        len = lsb_r_u32(&rb);
        lsb_r_str(&rb, lpath, sizeof(lpath));
    }
    LeaveCriticalSection(&g_lock);
    if (len && lpath[0] && pchFolder && cchMax > 0) {
        linux_to_win_path(lpath, pchFolder, cchMax);
        return (uint32_t)strlen(pchFolder) + 1;
    }
    if (pchFolder && cchMax > 0) pchFolder[0] = '\0';
    return 0;
}

/* MSVC x64 HIDDEN_RET_RDX: CSteamID GetAppOwner() */
static uint64_t *Apps_GetAppOwner(void *self, uint64_t *out) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    uint64_t sid = 0;
    if (rpc_locked(LSB_OP_APPS_GET_APP_OWNER, req, wb.pos, &rb)) sid = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    if (out) *out = sid;
    return out;
}

static const char *Apps_GetLaunchQueryParam(void *self, const char *key) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, key);
    char tmp[1024]; tmp[0] = 0;
    if (rpc_locked(LSB_OP_APPS_GET_LAUNCH_PARAM, req, wb.pos, &rb)) lsb_r_str(&rb, tmp, sizeof(tmp));
    const char *res = pool_dup(tmp);
    LeaveCriticalSection(&g_lock);
    return res;
}

static int Apps_GetAppBuildId(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    int r = 0;
    if (rpc_locked(LSB_OP_APPS_GET_BUILD_ID, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static int Apps_GetLaunchCommandLine(void *self, char *buf, int cubMax) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    int r = 0;
    if (rpc_locked(LSB_OP_APPS_GET_LAUNCH_CMDLINE, req, wb.pos, &rb)) {
        r = lsb_r_i32(&rb);
        char tmp[1024]; lsb_r_str(&rb, tmp, sizeof(tmp));
        if (buf && cubMax > 0) {
            size_t n = strlen(tmp);
            if (n >= (size_t)cubMax) n = (size_t)cubMax - 1;
            memcpy(buf, tmp, n); buf[n] = '\0';
        }
    }
    LeaveCriticalSection(&g_lock);
    return r;
}

static bool Apps_BIsTimedTrial(void *self, uint32_t *pAllowed, uint32_t *pPlayed) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    bool ok = false;
    if (rpc_locked(LSB_OP_APPS_B_IS_TIMED_TRIAL, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        uint32_t a = lsb_r_u32(&rb), p = lsb_r_u32(&rb);
        if (pAllowed) *pAllowed = a;
        if (pPlayed) *pPlayed = p;
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static uint32_t Apps_GetInstalledDepots(void *self, uint32_t app, uint32_t *pvecDepots, uint32_t cMaxDepots) {
    SteamObj *o = (SteamObj *)self;
    if (!pvecDepots || cMaxDepots == 0) return 0;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    lsb_w_u32(&wb, app); lsb_w_u32(&wb, cMaxDepots);
    uint32_t got = 0;
    if (rpc_locked(LSB_OP_APPS_GET_INSTALLED_DEPOTS, req, wb.pos, &rb)) {
        got = lsb_r_u32(&rb);
        if (got > cMaxDepots) got = cMaxDepots;
        for (uint32_t i = 0; i < got; i++) pvecDepots[i] = lsb_r_u32(&rb);
    }
    LeaveCriticalSection(&g_lock);
    return got;
}

static bool Apps_GetDlcDownloadProgress(void *self, uint32_t app, uint64_t *pDown, uint64_t *pTot) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u32(&wb, app);
    bool ok = false;
    if (rpc_locked(LSB_OP_APPS_GET_DLC_DOWNLOAD_PROGRESS, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        uint64_t d = lsb_r_u64(&rb), t = lsb_r_u64(&rb);
        if (pDown) *pDown = d;
        if (pTot) *pTot = t;
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static SteamAPICall_t Apps_GetFileDetails(void *self, const char *name) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[600]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    SteamAPICall_t c = 0;
    if (rpc_locked(LSB_OP_APPS_GET_FILE_DETAILS, req, wb.pos, &rb)) c = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    return c;
}

static void *g_apps008_vtbl[40];

/* ---------- ISteamUtils (010) ---------- */

static uint32_t utils_u32_op(void *self, uint32_t op) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[4]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe);
    uint32_t r = 0;
    if (rpc_locked(op, req, wb.pos, &rb)) r = lsb_r_u32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static uint32_t Utils_GetSecsAppActive(void *s) { return utils_u32_op(s, LSB_OP_UTILS_GET_SECS_APP_ACTIVE); }
static uint32_t Utils_GetSecsCompActive(void *s) { return utils_u32_op(s, LSB_OP_UTILS_GET_SECS_COMP_ACTIVE); }
static int Utils_GetConnectedUniverse(void *s) { return (int)utils_u32_op(s, LSB_OP_UTILS_GET_UNIVERSE); }
static uint32_t Utils_GetServerRealTime(void *s) { return utils_u32_op(s, LSB_OP_UTILS_GET_SERVER_TIME); }
static uint32_t Utils_GetAppID(void *s) { return utils_u32_op(s, LSB_OP_UTILS_GET_APP_ID); }

static const char *Utils_GetIPCountry(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[4]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe);
    char tmp[64]; tmp[0] = 0;
    if (rpc_locked(LSB_OP_UTILS_GET_IP_COUNTRY, req, wb.pos, &rb)) lsb_r_str(&rb, tmp, sizeof(tmp));
    const char *res = pool_dup(tmp);
    LeaveCriticalSection(&g_lock);
    return res;
}

static bool Utils_GetImageSize(void *self, int img, uint32_t *pw, uint32_t *ph) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, img);
    bool ok = false;
    if (rpc_locked(LSB_OP_UTILS_GET_IMAGE_SIZE, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        uint32_t w = lsb_r_u32(&rb), h = lsb_r_u32(&rb);
        if (pw) *pw = w;
        if (ph) *ph = h;
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool Utils_GetImageRGBA(void *self, int img, uint8_t *dest, int destSz) {
    SteamObj *o = (SteamObj *)self;
    if (!dest || destSz <= 0) return false;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, img); lsb_w_u32(&wb, (uint32_t)destSz);
    bool ok = false;
    if (rpc_locked(LSB_OP_UTILS_GET_IMAGE_RGBA, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        uint32_t len = lsb_r_u32(&rb);
        if (ok && len > 0) {
            if (len > (uint32_t)destSz) len = (uint32_t)destSz;
            lsb_r_bytes(&rb, dest, len);
        }
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static uint8_t Utils_GetCurrentBatteryPower(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[4]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe);
    uint8_t r = 255;
    if (rpc_locked(LSB_OP_UTILS_GET_BATTERY, req, wb.pos, &rb)) r = lsb_r_u8(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static bool Utils_IsAPICallCompleted(void *self, SteamAPICall_t call, bool *pbFailed) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_u64(&wb, call);
    bool done = false;
    if (rpc_locked(LSB_OP_IS_API_CALL_COMPLETED, req, wb.pos, &rb)) {
        done = lsb_r_u8(&rb) != 0;
        bool fail = lsb_r_u8(&rb) != 0;
        if (pbFailed) *pbFailed = fail;
    }
    LeaveCriticalSection(&g_lock);
    return done;
}

static int Utils_GetAPICallFailureReason(void *self, SteamAPICall_t call) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_u64(&wb, call);
    int r = 0;
    if (rpc_locked(LSB_OP_GET_API_CALL_FAILURE_REASON, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

__declspec(dllexport) bool __cdecl Steam_GetAPICallResult(HSteamPipe pipe, SteamAPICall_t hCall,
                                                          void *pCallback, int cubCallback,
                                                          int iCallbackExpected, bool *pbFailed);

static bool Utils_GetAPICallResult(void *self, SteamAPICall_t call, void *pCb, int cubCb,
                                   int iExp, bool *pbFailed) {
    return Steam_GetAPICallResult(((SteamObj *)self)->pipe, call, pCb, cubCb, iExp, pbFailed);
}

static uint32_t Utils_GetIPCCallCount(void *self) {
    (void)self;
    EnterCriticalSection(&g_lock);
    LsbBuf rb;
    uint32_t r = 0;
    if (rpc_locked(LSB_OP_GET_IPC_CALL_COUNT, NULL, 0, &rb)) r = lsb_r_u32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static const char *Utils_GetSteamUILanguage(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[4]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe);
    char tmp[64]; tmp[0] = 0;
    if (rpc_locked(LSB_OP_UTILS_GET_UI_LANG, req, wb.pos, &rb)) lsb_r_str(&rb, tmp, sizeof(tmp));
    const char *res = pool_dup(tmp[0] ? tmp : "english");
    LeaveCriticalSection(&g_lock);
    return res;
}

static bool Utils_IsBigPicture(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[4]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe);
    bool r = rpc_locked(LSB_OP_UTILS_IS_BIG_PICTURE, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return r;
}

static bool Utils_IsSteamDeck(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[4]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe);
    bool r = rpc_locked(LSB_OP_UTILS_IS_STEAM_DECK, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return r;
}

static SteamAPICall_t Utils_CheckFileSignature(void *self, const char *name) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[600]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_str(&wb, name);
    SteamAPICall_t c = 0;
    if (rpc_locked(LSB_OP_UTILS_CHECK_FILE_SIGNATURE, req, wb.pos, &rb)) c = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    return c;
}

static bool Utils_InitFilterText(void *self, uint32_t opts) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_u32(&wb, opts);
    bool r = rpc_locked(LSB_OP_UTILS_INIT_FILTER_TEXT, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return r;
}

static int Utils_FilterText(void *self, int eContext, uint64_t sid, const char *inMsg,
                            char *outMsg, uint32_t outCap) {
    SteamObj *o = (SteamObj *)self;
    if (!outMsg || outCap == 0) return 0;
    EnterCriticalSection(&g_lock);
    uint8_t req[2200]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, eContext); lsb_w_u64(&wb, sid);
    lsb_w_str(&wb, inMsg); lsb_w_u32(&wb, outCap);
    int r = 0;
    if (rpc_locked(LSB_OP_UTILS_FILTER_TEXT, req, wb.pos, &rb)) {
        r = lsb_r_i32(&rb);
        char tmp[2048]; lsb_r_str(&rb, tmp, sizeof(tmp));
        size_t n = strlen(tmp);
        if (n >= outCap) n = outCap - 1;
        memcpy(outMsg, tmp, n); outMsg[n] = '\0';
    } else {
        outMsg[0] = '\0';
    }
    LeaveCriticalSection(&g_lock);
    return r;
}

static void *g_utils010_vtbl[48];

/* ---------- ISteamFriends (017 & 018) ---------- */

static const char *Friends_GetPersonaName(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    char tmp[256]; tmp[0] = 0;
    if (rpc_locked(LSB_OP_FRIENDS_GET_PERSONA_NAME, req, wb.pos, &rb)) lsb_r_str(&rb, tmp, sizeof(tmp));
    const char *res = pool_dup(tmp);
    LeaveCriticalSection(&g_lock);
    return res;
}

static int Friends_GetPersonaState(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    int r = 0;
    if (rpc_locked(LSB_OP_FRIENDS_GET_PERSONA_STATE, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static int Friends_GetFriendCount(void *self, int flags) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_i32(&wb, flags);
    int r = 0;
    if (rpc_locked(LSB_OP_FRIENDS_GET_FRIEND_COUNT, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

/* MSVC x64 HIDDEN_RET_RDX: CSteamID GetFriendByIndex(int idx, int flags) */
static uint64_t *Friends_GetFriendByIndex(void *self, uint64_t *out, int idx, int flags) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_i32(&wb, idx); lsb_w_i32(&wb, flags);
    uint64_t sid = 0;
    if (rpc_locked(LSB_OP_FRIENDS_GET_FRIEND_BY_INDEX, req, wb.pos, &rb)) sid = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    if (out) *out = sid;
    return out;
}

static int Friends_GetFriendRelationship(void *self, uint64_t sid) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid);
    int r = 0;
    if (rpc_locked(LSB_OP_FRIENDS_GET_FRIEND_REL, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static int Friends_GetFriendPersonaState(void *self, uint64_t sid) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid);
    int r = 0;
    if (rpc_locked(LSB_OP_FRIENDS_GET_FRIEND_STATE, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static const char *Friends_GetFriendPersonaName(void *self, uint64_t sid) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid);
    char tmp[256]; tmp[0] = 0;
    if (rpc_locked(LSB_OP_FRIENDS_GET_FRIEND_NAME, req, wb.pos, &rb)) lsb_r_str(&rb, tmp, sizeof(tmp));
    const char *res = pool_dup(tmp);
    LeaveCriticalSection(&g_lock);
    return res;
}

static int Friends_GetFriendSteamLevel(void *self, uint64_t sid) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid);
    int r = 0;
    if (rpc_locked(LSB_OP_FRIENDS_GET_FRIEND_LEVEL, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static int friends_avatar(void *self, uint64_t sid, uint8_t kind) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[20]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid); lsb_w_u8(&wb, kind);
    int r = 0;
    if (rpc_locked(LSB_OP_FRIENDS_GET_AVATAR, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}
static int Friends_GetSmallAvatar(void *s, uint64_t sid) { return friends_avatar(s, sid, 0); }
static int Friends_GetMediumAvatar(void *s, uint64_t sid) { return friends_avatar(s, sid, 1); }
static int Friends_GetLargeAvatar(void *s, uint64_t sid) { return friends_avatar(s, sid, 2); }

static bool Friends_SetRichPresence(void *self, const char *k, const char *v) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[1024]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    lsb_w_str(&wb, k); lsb_w_str(&wb, v);
    bool r = rpc_locked(LSB_OP_FRIENDS_SET_RICH_PRESENCE, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return r;
}

static void Friends_ClearRichPresence(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    (void)rpc_locked(LSB_OP_FRIENDS_CLEAR_RICH_PRESENCE, req, wb.pos, &rb);
    LeaveCriticalSection(&g_lock);
}

#pragma pack(push, 8)
typedef struct {
    uint64_t m_gameID;
    uint32_t m_unGameIP;
    uint16_t m_usGamePort;
    uint16_t m_usQueryPort;
    uint64_t m_steamIDLobby;
} WinFriendGameInfo_t;

typedef struct {
    uint64_t m_steamIDUser;
    int32_t m_nGlobalRank;
    int32_t m_nScore;
    int32_t m_cDetails;
    uint64_t m_hUGC;
} WinLeaderboardEntry_t;
#pragma pack(pop)

static bool Friends_GetFriendGamePlayed(void *self, uint64_t sid, WinFriendGameInfo_t *pInfo) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid);
    bool ok = false;
    if (rpc_locked(LSB_OP_FRIENDS_GET_FRIEND_GAME_PLAYED, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        uint64_t gid = lsb_r_u64(&rb);
        uint32_t ip = lsb_r_u32(&rb);
        uint32_t ports = lsb_r_u32(&rb);
        uint64_t lobby = lsb_r_u64(&rb);
        if (ok && pInfo) {
            pInfo->m_gameID = gid;
            pInfo->m_unGameIP = ip;
            pInfo->m_usGamePort = (uint16_t)(ports & 0xFFFFu);
            pInfo->m_usQueryPort = (uint16_t)((ports >> 16) & 0xFFFFu);
            pInfo->m_steamIDLobby = lobby;
        }
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static int Friends_GetClanCount(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    int r = 0;
    if (rpc_locked(LSB_OP_FRIENDS_GET_CLAN_COUNT, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

/* MSVC x64 HIDDEN_RET_RDX: CSteamID GetClanByIndex(int iClan) */
static uint64_t *Friends_GetClanByIndex(void *self, uint64_t *out, int idx) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_i32(&wb, idx);
    uint64_t sid = 0;
    if (rpc_locked(LSB_OP_FRIENDS_GET_CLAN_BY_INDEX, req, wb.pos, &rb)) sid = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    if (out) *out = sid;
    return out;
}

static const char *Friends_GetClanName(void *self, uint64_t sid) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid);
    char tmp[256]; tmp[0] = 0;
    if (rpc_locked(LSB_OP_FRIENDS_GET_CLAN_NAME, req, wb.pos, &rb)) lsb_r_str(&rb, tmp, sizeof(tmp));
    const char *res = pool_dup(tmp);
    LeaveCriticalSection(&g_lock);
    return res;
}

static const char *Friends_GetClanTag(void *self, uint64_t sid) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid);
    char tmp[256]; tmp[0] = 0;
    if (rpc_locked(LSB_OP_FRIENDS_GET_CLAN_TAG, req, wb.pos, &rb)) lsb_r_str(&rb, tmp, sizeof(tmp));
    const char *res = pool_dup(tmp);
    LeaveCriticalSection(&g_lock);
    return res;
}

static bool Friends_RequestUserInformation(void *self, uint64_t sid, bool nameOnly) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[20]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid); lsb_w_u8(&wb, nameOnly ? 1 : 0);
    bool r = rpc_locked(LSB_OP_FRIENDS_REQUEST_USER_INFO, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return r;
}

static const char *Friends_GetFriendRichPresence(void *self, uint64_t sid, const char *key) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid); lsb_w_str(&wb, key);
    char tmp[512]; tmp[0] = 0;
    if (rpc_locked(LSB_OP_FRIENDS_GET_FRIEND_RICH_PRESENCE, req, wb.pos, &rb)) lsb_r_str(&rb, tmp, sizeof(tmp));
    const char *res = pool_dup(tmp);
    LeaveCriticalSection(&g_lock);
    return res;
}

static int Friends_GetFriendRPKeyCount(void *self, uint64_t sid) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid);
    int r = 0;
    if (rpc_locked(LSB_OP_FRIENDS_GET_FRIEND_RP_KEY_COUNT, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static const char *Friends_GetFriendRPKeyByIndex(void *self, uint64_t sid, int idx) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[20]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid); lsb_w_i32(&wb, idx);
    char tmp[256]; tmp[0] = 0;
    if (rpc_locked(LSB_OP_FRIENDS_GET_FRIEND_RP_KEY_BY_INDEX, req, wb.pos, &rb)) lsb_r_str(&rb, tmp, sizeof(tmp));
    const char *res = pool_dup(tmp);
    LeaveCriticalSection(&g_lock);
    return res;
}

static void Friends_RequestFriendRichPresence(void *self, uint64_t sid) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid);
    (void)rpc_locked(LSB_OP_FRIENDS_REQUEST_FRIEND_RP, req, wb.pos, &rb);
    LeaveCriticalSection(&g_lock);
}

static void *g_friends017_vtbl[88];
static void *g_friends018_vtbl[88];

/* ---------- ISteamUserStats (012 & 013 — MSVC overload order: Float BEFORE Int32!) ---------- */

static bool Stats_RequestCurrentStats(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    bool r = rpc_locked(LSB_OP_STATS_REQUEST_CURRENT, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return r;
}

static bool Stats_GetStatFloat(void *self, const char *name, float *pData) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    bool ok = false;
    if (rpc_locked(LSB_OP_STATS_GET_FLOAT, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        float v = lsb_r_f32(&rb);
        if (ok && pData) *pData = v;
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool Stats_GetStatInt32(void *self, const char *name, int32_t *pData) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    bool ok = false;
    if (rpc_locked(LSB_OP_STATS_GET_INT32, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        int32_t v = lsb_r_i32(&rb);
        if (ok && pData) *pData = v;
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool Stats_SetStatFloat(void *self, const char *name, float val) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name); lsb_w_f32(&wb, val);
    bool ok = rpc_locked(LSB_OP_STATS_SET_FLOAT, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool Stats_SetStatInt32(void *self, const char *name, int32_t val) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name); lsb_w_i32(&wb, val);
    bool ok = rpc_locked(LSB_OP_STATS_SET_INT32, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool Stats_UpdateAvgRateStat(void *self, const char *name, float cnt, double len) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[320]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    lsb_w_str(&wb, name); lsb_w_f32(&wb, cnt); lsb_w_f64(&wb, len);
    bool ok = rpc_locked(LSB_OP_STATS_UPDATE_AVG_RATE, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool Stats_GetAchievement(void *self, const char *name, bool *pbAch) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    bool ok = false;
    if (rpc_locked(LSB_OP_STATS_GET_ACHIEVEMENT, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        bool a = lsb_r_u8(&rb) != 0;
        if (ok && pbAch) *pbAch = a;
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool Stats_SetAchievement(void *self, const char *name) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    bool ok = rpc_locked(LSB_OP_STATS_SET_ACHIEVEMENT, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool Stats_ClearAchievement(void *self, const char *name) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    bool ok = rpc_locked(LSB_OP_STATS_CLEAR_ACHIEVEMENT, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool Stats_GetAchievementAndUnlockTime(void *self, const char *name, bool *pbAch, uint32_t *punTime) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    bool ok = false;
    if (rpc_locked(LSB_OP_STATS_GET_ACH_AND_TIME, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        bool a = lsb_r_u8(&rb) != 0;
        uint32_t t = lsb_r_u32(&rb);
        if (ok) { if (pbAch) *pbAch = a; if (punTime) *punTime = t; }
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool Stats_StoreStats(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    bool ok = rpc_locked(LSB_OP_STATS_STORE, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return ok;
}

static const char *Stats_GetAchDisplayAttr(void *self, const char *name, const char *key) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[512]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name); lsb_w_str(&wb, key);
    char tmp[512]; tmp[0] = 0;
    if (rpc_locked(LSB_OP_STATS_GET_ACH_DISPLAY_ATTR, req, wb.pos, &rb)) lsb_r_str(&rb, tmp, sizeof(tmp));
    const char *res = pool_dup(tmp);
    LeaveCriticalSection(&g_lock);
    return res;
}

static bool Stats_IndicateProgress(void *self, const char *name, uint32_t cur, uint32_t mx) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    lsb_w_u32(&wb, cur); lsb_w_u32(&wb, mx);
    bool ok = rpc_locked(LSB_OP_STATS_INDICATE_PROGRESS, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return ok;
}

static uint32_t Stats_GetNumAchievements(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    uint32_t r = 0;
    if (rpc_locked(LSB_OP_STATS_GET_NUM_ACH, req, wb.pos, &rb)) r = lsb_r_u32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static const char *Stats_GetAchievementName(void *self, uint32_t idx) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u32(&wb, idx);
    char tmp[256]; tmp[0] = 0;
    if (rpc_locked(LSB_OP_STATS_GET_ACH_NAME, req, wb.pos, &rb)) lsb_r_str(&rb, tmp, sizeof(tmp));
    const char *res = pool_dup(tmp);
    LeaveCriticalSection(&g_lock);
    return res;
}

static bool Stats_ResetAllStats(void *self, bool ach) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u8(&wb, ach ? 1 : 0);
    bool ok = rpc_locked(LSB_OP_STATS_RESET_ALL, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return ok;
}

static SteamAPICall_t Stats_FindOrCreateLeaderboard(void *self, const char *name, int sort, int disp) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[320]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    lsb_w_i32(&wb, sort); lsb_w_i32(&wb, disp);
    SteamAPICall_t c = 0;
    if (rpc_locked(LSB_OP_STATS_FIND_OR_CREATE_LB, req, wb.pos, &rb)) c = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    return c;
}

static SteamAPICall_t Stats_FindLeaderboard(void *self, const char *name) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    SteamAPICall_t c = 0;
    if (rpc_locked(LSB_OP_STATS_FIND_LEADERBOARD, req, wb.pos, &rb)) c = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    return c;
}

static SteamAPICall_t Stats_GetNumberOfCurrentPlayers(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    SteamAPICall_t c = 0;
    if (rpc_locked(LSB_OP_STATS_GET_NUM_PLAYERS, req, wb.pos, &rb)) c = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    return c;
}

static int Stats_GetAchievementIcon(void *self, const char *name) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    int r = 0;
    if (rpc_locked(LSB_OP_STATS_GET_ACH_ICON, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static SteamAPICall_t Stats_RequestUserStats(void *self, uint64_t sid) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid);
    SteamAPICall_t c = 0;
    if (rpc_locked(LSB_OP_STATS_REQUEST_USER_STATS, req, wb.pos, &rb)) c = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    return c;
}

static bool Stats_GetUserStatFloat(void *self, uint64_t sid, const char *name, float *pData) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[310]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid); lsb_w_str(&wb, name);
    bool ok = false;
    if (rpc_locked(LSB_OP_STATS_GET_USER_FLOAT, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        float v = lsb_r_f32(&rb);
        if (ok && pData) *pData = v;
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool Stats_GetUserStatInt32(void *self, uint64_t sid, const char *name, int32_t *pData) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[310]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid); lsb_w_str(&wb, name);
    bool ok = false;
    if (rpc_locked(LSB_OP_STATS_GET_USER_INT32, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        int32_t v = lsb_r_i32(&rb);
        if (ok && pData) *pData = v;
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool Stats_GetUserAchievement(void *self, uint64_t sid, const char *name, bool *pbAch) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[310]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid); lsb_w_str(&wb, name);
    bool ok = false;
    if (rpc_locked(LSB_OP_STATS_GET_USER_ACH, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        bool a = lsb_r_u8(&rb) != 0;
        if (ok && pbAch) *pbAch = a;
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool Stats_GetUserAchievementAndUnlockTime(void *self, uint64_t sid, const char *name,
                                                  bool *pbAch, uint32_t *punTime) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[310]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, sid); lsb_w_str(&wb, name);
    bool ok = false;
    if (rpc_locked(LSB_OP_STATS_GET_USER_ACH_TIME, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        bool a = lsb_r_u8(&rb) != 0;
        uint32_t t = lsb_r_u32(&rb);
        if (ok) { if (pbAch) *pbAch = a; if (punTime) *punTime = t; }
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static const char *Stats_GetLeaderboardName(void *self, uint64_t lb) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, lb);
    char tmp[256]; tmp[0] = 0;
    if (rpc_locked(LSB_OP_STATS_GET_LB_NAME, req, wb.pos, &rb)) lsb_r_str(&rb, tmp, sizeof(tmp));
    const char *res = pool_dup(tmp);
    LeaveCriticalSection(&g_lock);
    return res;
}

static int stats_lb_i32_op(void *self, uint32_t op, uint64_t lb) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, lb);
    int r = 0;
    if (rpc_locked(op, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}
static int Stats_GetLeaderboardEntryCount(void *s, uint64_t lb) { return stats_lb_i32_op(s, LSB_OP_STATS_GET_LB_ENTRY_COUNT, lb); }
static int Stats_GetLeaderboardSortMethod(void *s, uint64_t lb) { return stats_lb_i32_op(s, LSB_OP_STATS_GET_LB_SORT_METHOD, lb); }
static int Stats_GetLeaderboardDisplayType(void *s, uint64_t lb) { return stats_lb_i32_op(s, LSB_OP_STATS_GET_LB_DISPLAY_TYPE, lb); }

static SteamAPICall_t Stats_DownloadLeaderboardEntries(void *self, uint64_t lb, int eReq, int rStart, int rEnd) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[28]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, lb);
    lsb_w_i32(&wb, eReq); lsb_w_i32(&wb, rStart); lsb_w_i32(&wb, rEnd);
    SteamAPICall_t c = 0;
    if (rpc_locked(LSB_OP_STATS_DOWNLOAD_LB_ENTRIES, req, wb.pos, &rb)) c = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    return c;
}

static SteamAPICall_t Stats_DownloadLeaderboardEntriesForUsers(void *self, uint64_t lb, uint64_t *prgUsers, int cUsers) {
    SteamObj *o = (SteamObj *)self;
    if (!prgUsers || cUsers <= 0) return 0;
    if (cUsers > 100) cUsers = 100;
    EnterCriticalSection(&g_lock);
    uint8_t req[840]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, lb); lsb_w_u32(&wb, (uint32_t)cUsers);
    for (int i = 0; i < cUsers; i++) lsb_w_u64(&wb, prgUsers[i]);
    SteamAPICall_t c = 0;
    if (rpc_locked(LSB_OP_STATS_DOWNLOAD_LB_FOR_USERS, req, wb.pos, &rb)) c = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    return c;
}

static bool Stats_GetDownloadedLeaderboardEntry(void *self, uint64_t entries, int idx,
                                                WinLeaderboardEntry_t *pEntry, int32_t *pDetails, int cMax) {
    SteamObj *o = (SteamObj *)self;
    if (cMax < 0) cMax = 0;
    if (cMax > 64) cMax = 64;
    EnterCriticalSection(&g_lock);
    uint8_t req[24]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, entries);
    lsb_w_i32(&wb, idx); lsb_w_i32(&wb, cMax);
    bool ok = false;
    if (rpc_locked(LSB_OP_STATS_GET_DOWNLOADED_LB_ENTRY, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        uint64_t sid = lsb_r_u64(&rb);
        int32_t rank = lsb_r_i32(&rb);
        int32_t score = lsb_r_i32(&rb);
        int32_t cdet = lsb_r_i32(&rb);
        uint64_t ugc = lsb_r_u64(&rb);
        int32_t dcnt = lsb_r_i32(&rb);
        if (dcnt < 0) dcnt = 0;
        if (dcnt > cMax) dcnt = cMax;
        if (ok && pEntry) {
            pEntry->m_steamIDUser = sid;
            pEntry->m_nGlobalRank = rank;
            pEntry->m_nScore = score;
            pEntry->m_cDetails = cdet;
            pEntry->m_hUGC = ugc;
        }
        for (int32_t i = 0; i < dcnt; i++) {
            int32_t v = lsb_r_i32(&rb);
            if (ok && pDetails) pDetails[i] = v;
        }
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static SteamAPICall_t Stats_UploadLeaderboardScore(void *self, uint64_t lb, int method, int32_t score,
                                                   const int32_t *pDetails, int cDetails) {
    SteamObj *o = (SteamObj *)self;
    if (cDetails < 0 || !pDetails) cDetails = 0;
    if (cDetails > 64) cDetails = 64;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, lb);
    lsb_w_i32(&wb, method); lsb_w_i32(&wb, score); lsb_w_i32(&wb, cDetails);
    for (int i = 0; i < cDetails; i++) lsb_w_i32(&wb, pDetails[i]);
    SteamAPICall_t c = 0;
    if (rpc_locked(LSB_OP_STATS_UPLOAD_LB_SCORE, req, wb.pos, &rb)) c = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    return c;
}

static SteamAPICall_t Stats_AttachLeaderboardUGC(void *self, uint64_t lb, uint64_t ugc) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[24]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, lb); lsb_w_u64(&wb, ugc);
    SteamAPICall_t c = 0;
    if (rpc_locked(LSB_OP_STATS_ATTACH_LB_UGC, req, wb.pos, &rb)) c = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    return c;
}

static SteamAPICall_t Stats_RequestGlobalAchievementPercentages(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    SteamAPICall_t c = 0;
    if (rpc_locked(LSB_OP_STATS_REQUEST_GLOBAL_ACH_PCT, req, wb.pos, &rb)) c = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    return c;
}

static int Stats_GetMostAchievedAchievementInfo(void *self, char *pchName, uint32_t unBufLen,
                                                float *pflPct, bool *pbAch) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    int iter = -1;
    if (rpc_locked(LSB_OP_STATS_GET_MOST_ACH_INFO, req, wb.pos, &rb)) {
        iter = lsb_r_i32(&rb);
        char tmp[256]; lsb_r_str(&rb, tmp, sizeof(tmp));
        float pct = lsb_r_f32(&rb);
        bool ach = lsb_r_u8(&rb) != 0;
        if (iter != -1) {
            if (pchName && unBufLen > 0) {
                size_t n = strlen(tmp);
                if (n >= unBufLen) n = unBufLen - 1;
                memcpy(pchName, tmp, n); pchName[n] = '\0';
            }
            if (pflPct) *pflPct = pct;
            if (pbAch) *pbAch = ach;
        }
    }
    LeaveCriticalSection(&g_lock);
    return iter;
}

static int Stats_GetNextMostAchievedAchievementInfo(void *self, int iPrev, char *pchName, uint32_t unBufLen,
                                                    float *pflPct, bool *pbAch) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_i32(&wb, iPrev);
    int iter = -1;
    if (rpc_locked(LSB_OP_STATS_GET_NEXT_MOST_ACH_INFO, req, wb.pos, &rb)) {
        iter = lsb_r_i32(&rb);
        char tmp[256]; lsb_r_str(&rb, tmp, sizeof(tmp));
        float pct = lsb_r_f32(&rb);
        bool ach = lsb_r_u8(&rb) != 0;
        if (iter != -1) {
            if (pchName && unBufLen > 0) {
                size_t n = strlen(tmp);
                if (n >= unBufLen) n = unBufLen - 1;
                memcpy(pchName, tmp, n); pchName[n] = '\0';
            }
            if (pflPct) *pflPct = pct;
            if (pbAch) *pbAch = ach;
        }
    }
    LeaveCriticalSection(&g_lock);
    return iter;
}

static bool Stats_GetAchievementAchievedPercent(void *self, const char *name, float *pflPct) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    bool ok = false;
    if (rpc_locked(LSB_OP_STATS_GET_ACH_PCT, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        float pct = lsb_r_f32(&rb);
        if (ok && pflPct) *pflPct = pct;
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static SteamAPICall_t Stats_RequestGlobalStats(void *self, int nHistoryDays) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_i32(&wb, nHistoryDays);
    SteamAPICall_t c = 0;
    if (rpc_locked(LSB_OP_STATS_REQUEST_GLOBAL_STATS, req, wb.pos, &rb)) c = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    return c;
}

static bool Stats_GetGlobalStatDouble(void *self, const char *name, double *pData) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    bool ok = false;
    if (rpc_locked(LSB_OP_STATS_GET_GLOBAL_DOUBLE, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        double v = lsb_r_f64(&rb);
        if (ok && pData) *pData = v;
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool Stats_GetGlobalStatInt64(void *self, const char *name, int64_t *pData) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[300]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    bool ok = false;
    if (rpc_locked(LSB_OP_STATS_GET_GLOBAL_INT64, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        int64_t v = lsb_r_i64(&rb);
        if (ok && pData) *pData = v;
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static void *g_stats012_vtbl[56];
static void *g_stats013_vtbl[56];

/* ---------- ISteamRemoteStorage (016) ---------- */

static bool RS_FileWrite(void *self, const char *name, const void *data, int32_t len) {
    SteamObj *o = (SteamObj *)self;
    if (!name || len < 0 || (!data && len > 0) || (uint32_t)len > 2u * 1024u * 1024u) return false;
    EnterCriticalSection(&g_lock);
    uint32_t need = 600u + (uint32_t)len;
    uint8_t *tx = tx_ensure_locked(need);
    bool ok = false;
    if (tx) {
        LsbBuf wb, rb;
        lsb_w_init(&wb, tx, need);
        lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
        lsb_w_str(&wb, name); lsb_w_u32(&wb, (uint32_t)len);
        if (len) lsb_w_bytes(&wb, data, (uint32_t)len);
        ok = !wb.err && rpc_locked(LSB_OP_RS_FILE_WRITE, tx, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static int32_t RS_FileRead(void *self, const char *name, void *data, int32_t toRead) {
    SteamObj *o = (SteamObj *)self;
    if (!name || !data || toRead <= 0) return 0;
    EnterCriticalSection(&g_lock);
    uint8_t req[600]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    lsb_w_str(&wb, name); lsb_w_i32(&wb, toRead);
    int32_t got = 0;
    if (!wb.err && rpc_locked(LSB_OP_RS_FILE_READ, req, wb.pos, &rb)) {
        got = lsb_r_i32(&rb);
        if (rb.err || got < 0 || got > toRead || (uint32_t)got != rb.cap - rb.pos) got = 0;
        if (got > 0) lsb_r_bytes(&rb, data, (uint32_t)got);
    }
    LeaveCriticalSection(&g_lock);
    return got;
}

static bool rs_bool_name_op(void *self, uint32_t op, const char *name) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[600]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    bool r = rpc_locked(op, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return r;
}

static bool RS_FileForget(void *s, const char *n) { return rs_bool_name_op(s, LSB_OP_RS_FILE_FORGET, n); }
static bool RS_FileDelete(void *s, const char *n) { return rs_bool_name_op(s, LSB_OP_RS_FILE_DELETE, n); }
static bool RS_FileExists(void *s, const char *n) { return rs_bool_name_op(s, LSB_OP_RS_FILE_EXISTS, n); }
static bool RS_FilePersisted(void *s, const char *n) { return rs_bool_name_op(s, LSB_OP_RS_FILE_PERSISTED, n); }

static int32_t RS_GetFileSize(void *self, const char *name) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[600]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    int32_t r = 0;
    if (rpc_locked(LSB_OP_RS_GET_FILE_SIZE, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static int64_t RS_GetFileTimestamp(void *self, const char *name) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[600]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    int64_t r = 0;
    if (rpc_locked(LSB_OP_RS_GET_FILE_TIMESTAMP, req, wb.pos, &rb)) r = lsb_r_i64(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static int32_t RS_GetFileCount(void *self) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    int32_t r = 0;
    if (rpc_locked(LSB_OP_RS_GET_FILE_COUNT, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static const char *RS_GetFileNameAndSize(void *self, int idx, int32_t *pSize) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_i32(&wb, idx);
    char tmp[512]; tmp[0] = 0;
    if (rpc_locked(LSB_OP_RS_GET_FILE_NAME_AND_SIZE, req, wb.pos, &rb)) {
        int32_t sz = lsb_r_i32(&rb);
        lsb_r_str(&rb, tmp, sizeof(tmp));
        if (pSize) *pSize = sz;
    }
    const char *res = pool_dup(tmp);
    LeaveCriticalSection(&g_lock);
    return res;
}

static bool RS_GetQuota(void *self, uint64_t *pTot, uint64_t *pAvail) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    bool ok = false;
    if (rpc_locked(LSB_OP_RS_GET_QUOTA, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        uint64_t t = lsb_r_u64(&rb), a = lsb_r_u64(&rb);
        if (pTot) *pTot = t;
        if (pAvail) *pAvail = a;
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool RS_IsCloudAccount(void *s) { return apps_bool_op(s, LSB_OP_RS_IS_CLOUD_ACCOUNT); }
static bool RS_IsCloudApp(void *s) { return apps_bool_op(s, LSB_OP_RS_IS_CLOUD_APP); }
static void RS_SetCloudApp(void *self, bool en) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[12]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u8(&wb, en ? 1 : 0);
    (void)rpc_locked(LSB_OP_RS_SET_CLOUD_APP, req, wb.pos, &rb);
    LeaveCriticalSection(&g_lock);
}
static bool RS_BeginBatch(void *s) { return apps_bool_op(s, LSB_OP_RS_BEGIN_BATCH); }
static bool RS_EndBatch(void *s) { return apps_bool_op(s, LSB_OP_RS_END_BATCH); }

static SteamAPICall_t RS_FileWriteAsync(void *self, const char *name, const void *data, uint32_t len) {
    SteamObj *o = (SteamObj *)self;
    if (!name || (!data && len > 0) || len > 2u * 1024u * 1024u) return 0;
    EnterCriticalSection(&g_lock);
    uint32_t need = 600u + len;
    uint8_t *tx = tx_ensure_locked(need);
    SteamAPICall_t c = 0;
    if (tx) {
        LsbBuf wb, rb;
        lsb_w_init(&wb, tx, need);
        lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
        lsb_w_str(&wb, name); lsb_w_u32(&wb, len);
        if (len) lsb_w_bytes(&wb, data, len);
        if (!wb.err && rpc_locked(LSB_OP_RS_FILE_WRITE_ASYNC, tx, wb.pos, &rb)) c = lsb_r_u64(&rb);
    }
    LeaveCriticalSection(&g_lock);
    return c;
}

static SteamAPICall_t RS_FileReadAsync(void *self, const char *name, uint32_t offset, uint32_t toRead) {
    SteamObj *o = (SteamObj *)self;
    if (!name) return 0;
    EnterCriticalSection(&g_lock);
    uint8_t req[600]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    lsb_w_str(&wb, name); lsb_w_u32(&wb, offset); lsb_w_u32(&wb, toRead);
    SteamAPICall_t c = 0;
    if (rpc_locked(LSB_OP_RS_FILE_READ_ASYNC, req, wb.pos, &rb)) c = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    return c;
}

static bool RS_FileReadAsyncComplete(void *self, SteamAPICall_t call, void *buf, uint32_t toRead) {
    SteamObj *o = (SteamObj *)self;
    if (!call || (!buf && toRead > 0) || toRead > 2u * 1024u * 1024u) return false;
    EnterCriticalSection(&g_lock);
    uint8_t req[20]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user);
    lsb_w_u64(&wb, call); lsb_w_u32(&wb, toRead);
    bool ok = false;
    if (rpc_locked(LSB_OP_RS_FILE_READ_ASYNC_COMPLETE, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        uint32_t got = lsb_r_u32(&rb);
        ok = ok && !rb.err && got == toRead && got == rb.cap - rb.pos;
        if (ok) lsb_r_bytes(&rb, buf, got);
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static SteamAPICall_t RS_FileShare(void *self, const char *name) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[600]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    SteamAPICall_t c = 0;
    if (rpc_locked(LSB_OP_RS_FILE_SHARE, req, wb.pos, &rb)) c = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    return c;
}

static bool RS_SetSyncPlatforms(void *self, const char *name, int plat) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[600]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name); lsb_w_i32(&wb, plat);
    bool r = rpc_locked(LSB_OP_RS_SET_SYNC_PLATFORMS, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return r;
}

static uint64_t RS_WriteStreamOpen(void *self, const char *name) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[600]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    uint64_t h = 0;
    if (rpc_locked(LSB_OP_RS_WRITE_STREAM_OPEN, req, wb.pos, &rb)) h = lsb_r_u64(&rb);
    LeaveCriticalSection(&g_lock);
    return h;
}

static bool RS_WriteStreamWriteChunk(void *self, uint64_t h, const void *data, int32_t len) {
    SteamObj *o = (SteamObj *)self;
    if (len < 0 || (!data && len > 0) || (uint32_t)len > 2u * 1024u * 1024u) return false;
    EnterCriticalSection(&g_lock);
    uint32_t need = 32u + (uint32_t)len;
    uint8_t *tx = tx_ensure_locked(need);
    bool ok = false;
    if (tx) {
        LsbBuf wb, rb;
        lsb_w_init(&wb, tx, need);
        lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, h); lsb_w_u32(&wb, (uint32_t)len);
        if (len) lsb_w_bytes(&wb, data, (uint32_t)len);
        ok = !wb.err && rpc_locked(LSB_OP_RS_WRITE_STREAM_CHUNK, tx, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

static bool RS_WriteStreamClose(void *self, uint64_t h) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, h);
    bool r = rpc_locked(LSB_OP_RS_WRITE_STREAM_CLOSE, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return r;
}

static bool RS_WriteStreamCancel(void *self, uint64_t h) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[16]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_u64(&wb, h);
    bool r = rpc_locked(LSB_OP_RS_WRITE_STREAM_CANCEL, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return r;
}

static int RS_GetSyncPlatforms(void *self, const char *name) {
    SteamObj *o = (SteamObj *)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[600]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, o->pipe); lsb_w_i32(&wb, o->user); lsb_w_str(&wb, name);
    int r = 0;
    if (rpc_locked(LSB_OP_RS_GET_SYNC_PLATFORMS, req, wb.pos, &rb)) r = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return r;
}

static void *g_rs016_vtbl[64];

/* ---------- ISteamClient (017, 020, 021) ---------- */

static HSteamPipe Client_CreateSteamPipe(void *self) {
    (void)self;
    EnterCriticalSection(&g_lock);
    LsbBuf rb;
    HSteamPipe p = 0;
    if (rpc_locked(LSB_OP_CREATE_PIPE, NULL, 0, &rb)) p = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return p;
}

static bool Client_BReleaseSteamPipe(void *self, HSteamPipe pipe) {
    (void)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[4]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, pipe);
    bool r = rpc_locked(LSB_OP_RELEASE_PIPE, req, wb.pos, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return r;
}

static HSteamUser Client_ConnectToGlobalUser(void *self, HSteamPipe pipe) {
    (void)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[4]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, pipe);
    HSteamUser u = 0;
    if (rpc_locked(LSB_OP_CONNECT_GLOBAL_USER, req, wb.pos, &rb)) u = lsb_r_i32(&rb);
    LeaveCriticalSection(&g_lock);
    return u;
}

static HSteamUser Client_CreateLocalUser(void *self, HSteamPipe *pPipe, int atype) {
    (void)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[4]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, atype);
    HSteamUser u = 0;
    if (rpc_locked(LSB_OP_CREATE_LOCAL_USER, req, wb.pos, &rb)) {
        HSteamPipe p = lsb_r_i32(&rb);
        u = lsb_r_i32(&rb);
        if (pPipe) *pPipe = p;
    }
    LeaveCriticalSection(&g_lock);
    return u;
}

static void Client_ReleaseUser(void *self, HSteamPipe pipe, HSteamUser user) {
    (void)self;
    EnterCriticalSection(&g_lock);
    uint8_t req[8]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, pipe); lsb_w_i32(&wb, user);
    (void)rpc_locked(LSB_OP_RELEASE_USER, req, wb.pos, &rb);
    LeaveCriticalSection(&g_lock);
}

static void *resolve_iface_locked(HSteamUser user, HSteamPipe pipe, const char *ver) {
    if ((uintptr_t)ver < 0x10000 || !*ver) return NULL;
    if (strncmp(ver, "SteamUser0", 10) == 0) {
        int v = atoi(ver + 9);
        return alloc_obj_locked(v >= 23 ? (const void *)g_user023_vtbl : (const void *)g_user021_vtbl, pipe, user);
    }
    if (strncmp(ver, "STEAMAPPS_INTERFACE_VERSION", 27) == 0) {
        return alloc_obj_locked(g_apps008_vtbl, pipe, user);
    }
    if (strncmp(ver, "SteamUtils0", 11) == 0) {
        return alloc_obj_locked(g_utils010_vtbl, pipe, user);
    }
    if (strncmp(ver, "SteamFriends0", 13) == 0) {
        int v = atoi(ver + 12);
        return alloc_obj_locked(v >= 18 ? (const void *)g_friends018_vtbl : (const void *)g_friends017_vtbl, pipe, user);
    }
    if (strncmp(ver, "STEAMUSERSTATS_INTERFACE_VERSION", 32) == 0) {
        int v = atoi(ver + 32);
        return alloc_obj_locked(v >= 13 ? (const void *)g_stats013_vtbl : (const void *)g_stats012_vtbl, pipe, user);
    }
    if (strncmp(ver, "STEAMREMOTESTORAGE_INTERFACE_VERSION", 36) == 0) {
        return alloc_obj_locked(g_rs016_vtbl, pipe, user);
    }
    void **online = online_table(ver);
    if (online) return alloc_obj_locked(online, pipe, user);
    if (strncmp(ver, "SteamMatchMaking0", 17) == 0) {
        return alloc_obj_locked(g_mm_vtbl, pipe, user);
    }
    if (strncmp(ver, "SteamInput0", 11) == 0) {
        return alloc_obj_locked(g_input_vtbl, pipe, user);
    }
    if (strncmp(ver, "SteamController0", 16) == 0) {
        return alloc_obj_locked(g_controller_vtbl, pipe, user);
    }
    if (strncmp(ver, "STEAMREMOTEPLAY_INTERFACE_VERSION", 33) == 0) {
        return alloc_obj_locked(g_remoteplay_vtbl, pipe, user);
    }
    if (strncmp(ver, "SteamGameServer0", 16) == 0) {
        return alloc_obj_locked(g_gameserver_vtbl, pipe, user);
    }
    /* Secondary Steamworks interfaces: return safe non-null stub so games initializing
     * the full SDK interface table at startup never dereference NULL. */
    return alloc_obj_locked(g_stub_vtbl, pipe, user);
}

static void *Client_GetISteamUser(void *self, HSteamUser u, HSteamPipe p, const char *ver) {
    (void)self;
    if (!u || !p) return NULL;
    EnterCriticalSection(&g_lock);
    void *r = resolve_iface_locked(u, p, ver ? ver : "SteamUser023");
    LeaveCriticalSection(&g_lock);
    return r;
}

static void *Client_GetISteamFriends(void *self, HSteamUser u, HSteamPipe p, const char *ver) {
    (void)self;
    if (!u || !p) return NULL;
    EnterCriticalSection(&g_lock);
    void *r = resolve_iface_locked(u, p, ver ? ver : "SteamFriends017");
    LeaveCriticalSection(&g_lock);
    return r;
}

static void *Client_GetISteamUtils(void *self, HSteamPipe p, const char *ver) {
    (void)self;
    if (!p) return NULL;
    EnterCriticalSection(&g_lock);
    void *r = resolve_iface_locked(0, p, ver ? ver : "SteamUtils010");
    LeaveCriticalSection(&g_lock);
    return r;
}

static void *Client_GetISteamApps(void *self, HSteamUser u, HSteamPipe p, const char *ver) {
    (void)self;
    if (!u || !p) return NULL;
    EnterCriticalSection(&g_lock);
    void *r = resolve_iface_locked(u, p, ver ? ver : "STEAMAPPS_INTERFACE_VERSION008");
    LeaveCriticalSection(&g_lock);
    return r;
}

static void *Client_GetISteamUserStats(void *self, HSteamUser u, HSteamPipe p, const char *ver) {
    (void)self;
    if (!u || !p) return NULL;
    EnterCriticalSection(&g_lock);
    void *r = resolve_iface_locked(u, p, ver ? ver : "STEAMUSERSTATS_INTERFACE_VERSION012");
    LeaveCriticalSection(&g_lock);
    return r;
}

static void *Client_GetISteamRemoteStorage(void *self, HSteamUser u, HSteamPipe p, const char *ver) {
    (void)self;
    if (!u || !p) return NULL;
    EnterCriticalSection(&g_lock);
    void *r = resolve_iface_locked(u, p, ver ? ver : "STEAMREMOTESTORAGE_INTERFACE_VERSION016");
    LeaveCriticalSection(&g_lock);
    return r;
}

static void *Client_GetISteamMatchmaking(void *self, HSteamUser u, HSteamPipe p, const char *ver) {
    (void)self;
    if (!u || !p) return NULL;
    EnterCriticalSection(&g_lock);
    void *r = resolve_iface_locked(u, p, ver ? ver : LSB_MM_INTERFACE);
    LeaveCriticalSection(&g_lock);
    return r;
}

static void *Client_GetISteamNetworking(void *self, HSteamUser u, HSteamPipe p, const char *ver) {
    (void)self;
    if (!u || !p) return NULL;
    EnterCriticalSection(&g_lock);
    void *r = resolve_iface_locked(u, p, ver ? ver : LSB_NET_INTERFACE);
    LeaveCriticalSection(&g_lock);
    return r;
}

static void *Client_GetISteamGenericInterface(void *self, HSteamUser u, HSteamPipe p, const char *ver) {
    (void)self;
    if (!p) return NULL;
    EnterCriticalSection(&g_lock);
    void *r = resolve_iface_locked(u, p, ver);
    LeaveCriticalSection(&g_lock);
    return r;
}

static void *Client_GetStubInterface(void *self, HSteamUser u, HSteamPipe p, const char *ver) {
    (void)self;
    if (!p) return NULL;
    EnterCriticalSection(&g_lock);
    void *r = ((uintptr_t)ver >= 0x10000) ? resolve_iface_locked(u, p, ver) : alloc_obj_locked(g_stub_vtbl, p, u);
    LeaveCriticalSection(&g_lock);
    return r;
}

static uint32_t Client_GetIPCCallCount(void *self) {
    return Utils_GetIPCCallCount(self);
}

static bool Client_BShutdownIfAllPipesClosed(void *self) {
    (void)self;
    EnterCriticalSection(&g_lock);
    LsbBuf rb;
    bool r = rpc_locked(LSB_OP_SHUTDOWN_IF_ALL_PIPES_CLOSED, NULL, 0, &rb) && lsb_r_u8(&rb) != 0;
    LeaveCriticalSection(&g_lock);
    return r;
}

static void *g_client021_vtbl[44];
static void *g_client020_vtbl[44];
static void *g_client017_vtbl[44];
static SteamObj g_client021_obj;
static SteamObj g_client020_obj;
static SteamObj g_client017_obj;

/* ---------- Vtable initialization ---------- */

static void init_vtables(void) {
    for (int i = 0; i < 128; i++) g_stub_vtbl[i] = (void *)stub_ret_zero;

    for (int i = 0; i < 64; i++) {
        if (!g_lobby009[i]) g_lobby009[i] = (void *)stub_ret_zero;
        if (!g_networking006[i]) g_networking006[i] = (void *)stub_ret_zero;
    }
    /* Unrecognized versions retain the previous fallback. Never use the 009 ABI for calls. */
    for (int i = 0; i < 64; i++) g_mm_vtbl[i] = (void *)stub_ret_zero;
    g_mm_vtbl[12] = (void *)stub_ret_steamid_zero; /* GetLobbyByIndex */
    g_mm_vtbl[18] = (void *)stub_ret_steamid_zero; /* GetLobbyMemberByIndex */
    g_mm_vtbl[35] = (void *)stub_ret_steamid_zero; /* GetLobbyOwner */

    /* ISteamInput / ISteamController / ISteamRemotePlay / ISteamGameServer HIDDEN_RET_RDX slots */
    for (int i = 0; i < 64; i++) g_input_vtbl[i] = (void *)stub_ret_zero;
    g_input_vtbl[21] = (void *)stub_ret_analog_zero; /* GetAnalogActionData */
    for (int i = 0; i < 48; i++) g_controller_vtbl[i] = (void *)stub_ret_zero;
    g_controller_vtbl[15] = (void *)stub_ret_analog_zero; /* GetAnalogActionData */
    for (int i = 0; i < 32; i++) g_remoteplay_vtbl[i] = (void *)stub_ret_zero;
    g_remoteplay_vtbl[2] = (void *)stub_ret_steamid_zero; /* GetSessionSteamID */
    for (int i = 0; i < 64; i++) g_gameserver_vtbl[i] = (void *)stub_ret_zero;
    g_gameserver_vtbl[10] = (void *)stub_ret_steamid_zero; /* GetSteamID */
    g_gameserver_vtbl[39] = (void *)stub_ret_steamid_zero; /* CreateUnauthenticatedUserConnection */

    /* ISteamUser023 */
    for (int i = 0; i < 40; i++) g_user023_vtbl[i] = (void *)stub_ret_zero;
    g_user023_vtbl[0]  = (void *)User_GetHSteamUser;
    g_user023_vtbl[1]  = (void *)User_BLoggedOn;
    g_user023_vtbl[2]  = (void *)User_GetSteamID;
    g_user023_vtbl[6]  = (void *)User_GetUserDataFolder;
    g_user023_vtbl[13] = (void *)User_GetAuthSessionTicket;
    g_user023_vtbl[17] = (void *)User_CancelAuthTicket;
    g_user023_vtbl[18] = (void *)User_HasLicenseForApp;
    g_user023_vtbl[19] = (void *)User_BIsBehindNAT;
    g_user023_vtbl[23] = (void *)User_GetGameBadgeLevel;
    g_user023_vtbl[24] = (void *)User_GetPlayerSteamLevel;

    /* ISteamUser021 (no GetAuthTicketForWebApi at slot 14 -> slots 14+ shifted -1) */
    for (int i = 0; i < 40; i++) g_user021_vtbl[i] = (void *)stub_ret_zero;
    g_user021_vtbl[0]  = (void *)User_GetHSteamUser;
    g_user021_vtbl[1]  = (void *)User_BLoggedOn;
    g_user021_vtbl[2]  = (void *)User_GetSteamID;
    g_user021_vtbl[6]  = (void *)User_GetUserDataFolder;
    g_user021_vtbl[13] = (void *)User_GetAuthSessionTicket;
    g_user021_vtbl[16] = (void *)User_CancelAuthTicket;
    g_user021_vtbl[17] = (void *)User_HasLicenseForApp;
    g_user021_vtbl[18] = (void *)User_BIsBehindNAT;
    g_user021_vtbl[22] = (void *)User_GetGameBadgeLevel;
    g_user021_vtbl[23] = (void *)User_GetPlayerSteamLevel;

    /* ISteamApps008 */
    for (int i = 0; i < 40; i++) g_apps008_vtbl[i] = (void *)stub_ret_zero;
    g_apps008_vtbl[0]  = (void *)Apps_BIsSubscribed;
    g_apps008_vtbl[1]  = (void *)Apps_BIsLowViolence;
    g_apps008_vtbl[2]  = (void *)Apps_BIsCybercafe;
    g_apps008_vtbl[3]  = (void *)Apps_BIsVACBanned;
    g_apps008_vtbl[4]  = (void *)Apps_GetCurrentGameLanguage;
    g_apps008_vtbl[5]  = (void *)Apps_GetAvailableGameLanguages;
    g_apps008_vtbl[6]  = (void *)Apps_BIsSubscribedApp;
    g_apps008_vtbl[7]  = (void *)Apps_BIsDlcInstalled;
    g_apps008_vtbl[8]  = (void *)Apps_GetEarliestPurchaseUnixTime;
    g_apps008_vtbl[9]  = (void *)Apps_BIsFreeWeekend;
    g_apps008_vtbl[10] = (void *)Apps_GetDLCCount;
    g_apps008_vtbl[11] = (void *)Apps_BGetDLCDataByIndex;
    g_apps008_vtbl[15] = (void *)Apps_GetCurrentBetaName;
    g_apps008_vtbl[17] = (void *)Apps_GetInstalledDepots;
    g_apps008_vtbl[18] = (void *)Apps_GetAppInstallDir;
    g_apps008_vtbl[19] = (void *)Apps_BIsAppInstalled;
    g_apps008_vtbl[20] = (void *)Apps_GetAppOwner;
    g_apps008_vtbl[21] = (void *)Apps_GetLaunchQueryParam;
    g_apps008_vtbl[22] = (void *)Apps_GetDlcDownloadProgress;
    g_apps008_vtbl[23] = (void *)Apps_GetAppBuildId;
    g_apps008_vtbl[25] = (void *)Apps_GetFileDetails;
    g_apps008_vtbl[26] = (void *)Apps_GetLaunchCommandLine;
    g_apps008_vtbl[27] = (void *)Apps_BIsFamilySharing;
    g_apps008_vtbl[28] = (void *)Apps_BIsTimedTrial;

    /* ISteamUtils010 */
    for (int i = 0; i < 48; i++) g_utils010_vtbl[i] = (void *)stub_ret_zero;
    g_utils010_vtbl[0]  = (void *)Utils_GetSecsAppActive;
    g_utils010_vtbl[1]  = (void *)Utils_GetSecsCompActive;
    g_utils010_vtbl[2]  = (void *)Utils_GetConnectedUniverse;
    g_utils010_vtbl[3]  = (void *)Utils_GetServerRealTime;
    g_utils010_vtbl[4]  = (void *)Utils_GetIPCountry;
    g_utils010_vtbl[5]  = (void *)Utils_GetImageSize;
    g_utils010_vtbl[6]  = (void *)Utils_GetImageRGBA;
    g_utils010_vtbl[8]  = (void *)Utils_GetCurrentBatteryPower;
    g_utils010_vtbl[9]  = (void *)Utils_GetAppID;
    g_utils010_vtbl[11] = (void *)Utils_IsAPICallCompleted;
    g_utils010_vtbl[12] = (void *)Utils_GetAPICallFailureReason;
    g_utils010_vtbl[13] = (void *)Utils_GetAPICallResult;
    g_utils010_vtbl[15] = (void *)Utils_GetIPCCallCount;
    g_utils010_vtbl[19] = (void *)Utils_CheckFileSignature;
    g_utils010_vtbl[23] = (void *)Utils_GetSteamUILanguage;
    g_utils010_vtbl[26] = (void *)Utils_IsBigPicture;
    g_utils010_vtbl[31] = (void *)Utils_InitFilterText;
    g_utils010_vtbl[32] = (void *)Utils_FilterText;
    g_utils010_vtbl[34] = (void *)Utils_IsSteamDeck;

    /* ISteamFriends017 (SetPersonaName at slot 1) */
    for (int i = 0; i < 88; i++) g_friends017_vtbl[i] = (void *)stub_ret_zero;
    g_friends017_vtbl[0]  = (void *)Friends_GetPersonaName;
    g_friends017_vtbl[2]  = (void *)Friends_GetPersonaState;
    g_friends017_vtbl[3]  = (void *)Friends_GetFriendCount;
    g_friends017_vtbl[4]  = (void *)Friends_GetFriendByIndex;
    g_friends017_vtbl[5]  = (void *)Friends_GetFriendRelationship;
    g_friends017_vtbl[6]  = (void *)Friends_GetFriendPersonaState;
    g_friends017_vtbl[7]  = (void *)Friends_GetFriendPersonaName;
    g_friends017_vtbl[8]  = (void *)Friends_GetFriendGamePlayed;
    g_friends017_vtbl[9]  = (void *)stub_ret_empty_str;
    g_friends017_vtbl[10] = (void *)Friends_GetFriendSteamLevel;
    g_friends017_vtbl[11] = (void *)stub_ret_empty_str;
    g_friends017_vtbl[14] = (void *)stub_ret_empty_str;
    g_friends017_vtbl[18] = (void *)Friends_GetClanCount;
    g_friends017_vtbl[19] = (void *)Friends_GetClanByIndex;
    g_friends017_vtbl[20] = (void *)Friends_GetClanName;
    g_friends017_vtbl[21] = (void *)Friends_GetClanTag;
    g_friends017_vtbl[25] = (void *)stub_ret_steamid_zero; /* GetFriendFromSourceByIndex */
    g_friends017_vtbl[34] = (void *)Friends_GetSmallAvatar;
    g_friends017_vtbl[35] = (void *)Friends_GetMediumAvatar;
    g_friends017_vtbl[36] = (void *)Friends_GetLargeAvatar;
    g_friends017_vtbl[37] = (void *)Friends_RequestUserInformation;
    g_friends017_vtbl[39] = (void *)stub_ret_steamid_zero; /* GetClanOwner */
    g_friends017_vtbl[41] = (void *)stub_ret_steamid_zero; /* GetClanOfficerByIndex */
    g_friends017_vtbl[43] = (void *)Friends_SetRichPresence;
    g_friends017_vtbl[44] = (void *)Friends_ClearRichPresence;
    g_friends017_vtbl[45] = (void *)Friends_GetFriendRichPresence;
    g_friends017_vtbl[46] = (void *)Friends_GetFriendRPKeyCount;
    g_friends017_vtbl[47] = (void *)Friends_GetFriendRPKeyByIndex;
    g_friends017_vtbl[48] = (void *)Friends_RequestFriendRichPresence;
    g_friends017_vtbl[51] = (void *)stub_ret_steamid_zero; /* GetCoplayFriend */
    g_friends017_vtbl[57] = (void *)stub_ret_steamid_zero; /* GetChatMemberByIndex */
    g_friends017_vtbl[78] = (void *)stub_ret_empty_str;

    /* ISteamFriends018 (SetPersonaName & GetUserRestrictions removed) */
    for (int i = 0; i < 88; i++) g_friends018_vtbl[i] = (void *)stub_ret_zero;
    g_friends018_vtbl[0]  = (void *)Friends_GetPersonaName;
    g_friends018_vtbl[1]  = (void *)Friends_GetPersonaState;
    g_friends018_vtbl[2]  = (void *)Friends_GetFriendCount;
    g_friends018_vtbl[3]  = (void *)Friends_GetFriendByIndex;
    g_friends018_vtbl[4]  = (void *)Friends_GetFriendRelationship;
    g_friends018_vtbl[5]  = (void *)Friends_GetFriendPersonaState;
    g_friends018_vtbl[6]  = (void *)Friends_GetFriendPersonaName;
    g_friends018_vtbl[7]  = (void *)Friends_GetFriendGamePlayed;
    g_friends018_vtbl[8]  = (void *)stub_ret_empty_str;
    g_friends018_vtbl[9]  = (void *)Friends_GetFriendSteamLevel;
    g_friends018_vtbl[10] = (void *)stub_ret_empty_str;
    g_friends018_vtbl[13] = (void *)stub_ret_empty_str;
    g_friends018_vtbl[17] = (void *)Friends_GetClanCount;
    g_friends018_vtbl[18] = (void *)Friends_GetClanByIndex;
    g_friends018_vtbl[19] = (void *)Friends_GetClanName;
    g_friends018_vtbl[20] = (void *)Friends_GetClanTag;
    g_friends018_vtbl[24] = (void *)stub_ret_steamid_zero;
    g_friends018_vtbl[33] = (void *)Friends_GetSmallAvatar;
    g_friends018_vtbl[34] = (void *)Friends_GetMediumAvatar;
    g_friends018_vtbl[35] = (void *)Friends_GetLargeAvatar;
    g_friends018_vtbl[36] = (void *)Friends_RequestUserInformation;
    g_friends018_vtbl[38] = (void *)stub_ret_steamid_zero;
    g_friends018_vtbl[40] = (void *)stub_ret_steamid_zero;
    g_friends018_vtbl[41] = (void *)Friends_SetRichPresence;
    g_friends018_vtbl[42] = (void *)Friends_ClearRichPresence;
    g_friends018_vtbl[43] = (void *)Friends_GetFriendRichPresence;
    g_friends018_vtbl[44] = (void *)Friends_GetFriendRPKeyCount;
    g_friends018_vtbl[45] = (void *)Friends_GetFriendRPKeyByIndex;
    g_friends018_vtbl[46] = (void *)Friends_RequestFriendRichPresence;
    g_friends018_vtbl[49] = (void *)stub_ret_steamid_zero;
    g_friends018_vtbl[55] = (void *)stub_ret_steamid_zero;
    g_friends018_vtbl[76] = (void *)stub_ret_empty_str;

    /* ISteamUserStats012 (RequestCurrentStats at slot 0; MSVC overload order: Float/Double BEFORE Int!) */
    for (int i = 0; i < 56; i++) g_stats012_vtbl[i] = (void *)stub_ret_zero;
    g_stats012_vtbl[0]  = (void *)Stats_RequestCurrentStats;
    g_stats012_vtbl[1]  = (void *)Stats_GetStatFloat;
    g_stats012_vtbl[2]  = (void *)Stats_GetStatInt32;
    g_stats012_vtbl[3]  = (void *)Stats_SetStatFloat;
    g_stats012_vtbl[4]  = (void *)Stats_SetStatInt32;
    g_stats012_vtbl[5]  = (void *)Stats_UpdateAvgRateStat;
    g_stats012_vtbl[6]  = (void *)Stats_GetAchievement;
    g_stats012_vtbl[7]  = (void *)Stats_SetAchievement;
    g_stats012_vtbl[8]  = (void *)Stats_ClearAchievement;
    g_stats012_vtbl[9]  = (void *)Stats_GetAchievementAndUnlockTime;
    g_stats012_vtbl[10] = (void *)Stats_StoreStats;
    g_stats012_vtbl[11] = (void *)Stats_GetAchievementIcon;
    g_stats012_vtbl[12] = (void *)Stats_GetAchDisplayAttr;
    g_stats012_vtbl[13] = (void *)Stats_IndicateProgress;
    g_stats012_vtbl[14] = (void *)Stats_GetNumAchievements;
    g_stats012_vtbl[15] = (void *)Stats_GetAchievementName;
    g_stats012_vtbl[16] = (void *)Stats_RequestUserStats;
    g_stats012_vtbl[17] = (void *)Stats_GetUserStatFloat;
    g_stats012_vtbl[18] = (void *)Stats_GetUserStatInt32;
    g_stats012_vtbl[19] = (void *)Stats_GetUserAchievement;
    g_stats012_vtbl[20] = (void *)Stats_GetUserAchievementAndUnlockTime;
    g_stats012_vtbl[21] = (void *)Stats_ResetAllStats;
    g_stats012_vtbl[22] = (void *)Stats_FindOrCreateLeaderboard;
    g_stats012_vtbl[23] = (void *)Stats_FindLeaderboard;
    g_stats012_vtbl[24] = (void *)Stats_GetLeaderboardName;
    g_stats012_vtbl[25] = (void *)Stats_GetLeaderboardEntryCount;
    g_stats012_vtbl[26] = (void *)Stats_GetLeaderboardSortMethod;
    g_stats012_vtbl[27] = (void *)Stats_GetLeaderboardDisplayType;
    g_stats012_vtbl[28] = (void *)Stats_DownloadLeaderboardEntries;
    g_stats012_vtbl[29] = (void *)Stats_DownloadLeaderboardEntriesForUsers;
    g_stats012_vtbl[30] = (void *)Stats_GetDownloadedLeaderboardEntry;
    g_stats012_vtbl[31] = (void *)Stats_UploadLeaderboardScore;
    g_stats012_vtbl[32] = (void *)Stats_AttachLeaderboardUGC;
    g_stats012_vtbl[33] = (void *)Stats_GetNumberOfCurrentPlayers;
    g_stats012_vtbl[34] = (void *)Stats_RequestGlobalAchievementPercentages;
    g_stats012_vtbl[35] = (void *)Stats_GetMostAchievedAchievementInfo;
    g_stats012_vtbl[36] = (void *)Stats_GetNextMostAchievedAchievementInfo;
    g_stats012_vtbl[37] = (void *)Stats_GetAchievementAchievedPercent;
    g_stats012_vtbl[38] = (void *)Stats_RequestGlobalStats;
    g_stats012_vtbl[39] = (void *)Stats_GetGlobalStatDouble;
    g_stats012_vtbl[40] = (void *)Stats_GetGlobalStatInt64;

    /* ISteamUserStats013 (RequestCurrentStats removed -> every slot shifted -1!) */
    for (int i = 0; i < 56; i++) g_stats013_vtbl[i] = (void *)stub_ret_zero;
    g_stats013_vtbl[0]  = (void *)Stats_GetStatFloat;
    g_stats013_vtbl[1]  = (void *)Stats_GetStatInt32;
    g_stats013_vtbl[2]  = (void *)Stats_SetStatFloat;
    g_stats013_vtbl[3]  = (void *)Stats_SetStatInt32;
    g_stats013_vtbl[4]  = (void *)Stats_UpdateAvgRateStat;
    g_stats013_vtbl[5]  = (void *)Stats_GetAchievement;
    g_stats013_vtbl[6]  = (void *)Stats_SetAchievement;
    g_stats013_vtbl[7]  = (void *)Stats_ClearAchievement;
    g_stats013_vtbl[8]  = (void *)Stats_GetAchievementAndUnlockTime;
    g_stats013_vtbl[9]  = (void *)Stats_StoreStats;
    g_stats013_vtbl[10] = (void *)Stats_GetAchievementIcon;
    g_stats013_vtbl[11] = (void *)Stats_GetAchDisplayAttr;
    g_stats013_vtbl[12] = (void *)Stats_IndicateProgress;
    g_stats013_vtbl[13] = (void *)Stats_GetNumAchievements;
    g_stats013_vtbl[14] = (void *)Stats_GetAchievementName;
    g_stats013_vtbl[15] = (void *)Stats_RequestUserStats;
    g_stats013_vtbl[16] = (void *)Stats_GetUserStatFloat;
    g_stats013_vtbl[17] = (void *)Stats_GetUserStatInt32;
    g_stats013_vtbl[18] = (void *)Stats_GetUserAchievement;
    g_stats013_vtbl[19] = (void *)Stats_GetUserAchievementAndUnlockTime;
    g_stats013_vtbl[20] = (void *)Stats_ResetAllStats;
    g_stats013_vtbl[21] = (void *)Stats_FindOrCreateLeaderboard;
    g_stats013_vtbl[22] = (void *)Stats_FindLeaderboard;
    g_stats013_vtbl[23] = (void *)Stats_GetLeaderboardName;
    g_stats013_vtbl[24] = (void *)Stats_GetLeaderboardEntryCount;
    g_stats013_vtbl[25] = (void *)Stats_GetLeaderboardSortMethod;
    g_stats013_vtbl[26] = (void *)Stats_GetLeaderboardDisplayType;
    g_stats013_vtbl[27] = (void *)Stats_DownloadLeaderboardEntries;
    g_stats013_vtbl[28] = (void *)Stats_DownloadLeaderboardEntriesForUsers;
    g_stats013_vtbl[29] = (void *)Stats_GetDownloadedLeaderboardEntry;
    g_stats013_vtbl[30] = (void *)Stats_UploadLeaderboardScore;
    g_stats013_vtbl[31] = (void *)Stats_AttachLeaderboardUGC;
    g_stats013_vtbl[32] = (void *)Stats_GetNumberOfCurrentPlayers;
    g_stats013_vtbl[33] = (void *)Stats_RequestGlobalAchievementPercentages;
    g_stats013_vtbl[34] = (void *)Stats_GetMostAchievedAchievementInfo;
    g_stats013_vtbl[35] = (void *)Stats_GetNextMostAchievedAchievementInfo;
    g_stats013_vtbl[36] = (void *)Stats_GetAchievementAchievedPercent;
    g_stats013_vtbl[37] = (void *)Stats_RequestGlobalStats;
    g_stats013_vtbl[38] = (void *)Stats_GetGlobalStatDouble;
    g_stats013_vtbl[39] = (void *)Stats_GetGlobalStatInt64;

    /* ISteamRemoteStorage016 */
    for (int i = 0; i < 64; i++) g_rs016_vtbl[i] = (void *)stub_ret_zero;
    g_rs016_vtbl[0]  = (void *)RS_FileWrite;
    g_rs016_vtbl[1]  = (void *)RS_FileRead;
    g_rs016_vtbl[2]  = (void *)RS_FileWriteAsync;
    g_rs016_vtbl[3]  = (void *)RS_FileReadAsync;
    g_rs016_vtbl[4]  = (void *)RS_FileReadAsyncComplete;
    g_rs016_vtbl[5]  = (void *)RS_FileForget;
    g_rs016_vtbl[6]  = (void *)RS_FileDelete;
    g_rs016_vtbl[7]  = (void *)RS_FileShare;
    g_rs016_vtbl[8]  = (void *)RS_SetSyncPlatforms;
    g_rs016_vtbl[9]  = (void *)RS_WriteStreamOpen;
    g_rs016_vtbl[10] = (void *)RS_WriteStreamWriteChunk;
    g_rs016_vtbl[11] = (void *)RS_WriteStreamClose;
    g_rs016_vtbl[12] = (void *)RS_WriteStreamCancel;
    g_rs016_vtbl[13] = (void *)RS_FileExists;
    g_rs016_vtbl[14] = (void *)RS_FilePersisted;
    g_rs016_vtbl[15] = (void *)RS_GetFileSize;
    g_rs016_vtbl[16] = (void *)RS_GetFileTimestamp;
    g_rs016_vtbl[17] = (void *)RS_GetSyncPlatforms;
    g_rs016_vtbl[18] = (void *)RS_GetFileCount;
    g_rs016_vtbl[19] = (void *)RS_GetFileNameAndSize;
    g_rs016_vtbl[20] = (void *)RS_GetQuota;
    g_rs016_vtbl[21] = (void *)RS_IsCloudAccount;
    g_rs016_vtbl[22] = (void *)RS_IsCloudApp;
    g_rs016_vtbl[23] = (void *)RS_SetCloudApp;
    g_rs016_vtbl[57] = (void *)RS_BeginBatch;
    g_rs016_vtbl[58] = (void *)RS_EndBatch;

    /* ISteamClient021 & ISteamClient020 (common slots 0..24) */
    for (int i = 0; i < 44; i++) {
        g_client021_vtbl[i] = (void *)Client_GetStubInterface;
        g_client020_vtbl[i] = (void *)Client_GetStubInterface;
    }
    void **both[2] = { g_client021_vtbl, g_client020_vtbl };
    for (int k = 0; k < 2; k++) {
        both[k][0]  = (void *)Client_CreateSteamPipe;
        both[k][1]  = (void *)Client_BReleaseSteamPipe;
        both[k][2]  = (void *)Client_ConnectToGlobalUser;
        both[k][3]  = (void *)Client_CreateLocalUser;
        both[k][4]  = (void *)Client_ReleaseUser;
        both[k][5]  = (void *)Client_GetISteamUser;
        both[k][6]  = (void *)Client_GetStubInterface; /* GameServer */
        both[k][7]  = (void *)stub_ret_zero;           /* SetLocalIPBinding */
        both[k][8]  = (void *)Client_GetISteamFriends;
        both[k][9]  = (void *)Client_GetISteamUtils;
        both[k][10] = (void *)Client_GetISteamMatchmaking;
        both[k][11] = (void *)Client_GetStubInterface; /* MatchmakingServers */
        both[k][12] = (void *)Client_GetISteamGenericInterface;
        both[k][13] = (void *)Client_GetISteamUserStats;
        both[k][14] = (void *)Client_GetStubInterface; /* GameServerStats */
        both[k][15] = (void *)Client_GetISteamApps;
        both[k][16] = (void *)Client_GetISteamNetworking;
        both[k][17] = (void *)Client_GetISteamRemoteStorage;
        both[k][18] = (void *)Client_GetStubInterface; /* Screenshots */
        both[k][19] = (void *)Client_GetStubInterface; /* GameSearch */
        both[k][20] = (void *)stub_ret_zero;           /* RunFrame */
        both[k][21] = (void *)Client_GetIPCCallCount;
        both[k][22] = (void *)stub_ret_zero;           /* SetWarningMessageHook */
        both[k][23] = (void *)Client_BShutdownIfAllPipesClosed;
        both[k][24] = (void *)Client_GetStubInterface; /* HTTP */
    }
    /* Non-interface void/bool slots in ISteamClient021 vs 020:
     * 021: [30] DEPRECATED_Set_SteamAPI_CPostAPIResultInProcess, [31] DEPRECATED_Remove, [32] Set_SteamAPI_CCheckCallbackRegisteredInProcess
     * 020: [32] DEPRECATED_Set, [33] DEPRECATED_Remove, [34] Set_SteamAPI_CCheckCallbackRegisteredInProcess */
    g_client021_vtbl[30] = (void *)stub_ret_zero;
    g_client021_vtbl[31] = (void *)stub_ret_zero;
    g_client021_vtbl[32] = (void *)stub_ret_zero;
    g_client020_vtbl[32] = (void *)stub_ret_zero;
    g_client020_vtbl[33] = (void *)stub_ret_zero;
    g_client020_vtbl[34] = (void *)stub_ret_zero;

    g_client021_obj.vtbl = g_client021_vtbl;
    g_client020_obj.vtbl = g_client020_vtbl;

    /* ISteamClient017 & ISteamClient018 (pre-GameSearch: RunFrame at slot 19) */
    for (int i = 0; i < 44; i++) {
        g_client017_vtbl[i] = (void *)Client_GetStubInterface;
    }
    for (int i = 0; i <= 18; i++) {
        g_client017_vtbl[i] = g_client020_vtbl[i];
    }
    g_client017_vtbl[19] = (void *)stub_ret_zero;                    /* RunFrame */
    g_client017_vtbl[20] = (void *)Client_GetIPCCallCount;            /* GetIPCCallCount */
    g_client017_vtbl[21] = (void *)stub_ret_zero;                    /* SetWarningMessageHook */
    g_client017_vtbl[22] = (void *)Client_BShutdownIfAllPipesClosed; /* BShutdownIfAllPipesClosed */
    g_client017_vtbl[31] = (void *)stub_ret_zero;                    /* DEPRECATED_Set_SteamAPI_CPostAPIResultInProcess */
    g_client017_vtbl[32] = (void *)stub_ret_zero;                    /* DEPRECATED_Remove_SteamAPI_CPostAPIResultInProcess */
    g_client017_vtbl[33] = (void *)stub_ret_zero;                    /* Set_SteamAPI_CCheckCallbackRegisteredInProcess */
    g_client017_obj.vtbl = g_client017_vtbl;
}

/* ---------- Exported C entry points ---------- */

__declspec(dllexport) void * __cdecl CreateInterface(const char *pName, int *pReturnCode) {
    if (!pName) {
        if (pReturnCode) *pReturnCode = 1;
        return NULL;
    }
    EnterCriticalSection(&g_lock);
    bool connected = ensure_connected_locked();
    LeaveCriticalSection(&g_lock);
    if (!connected) {
        /* Bridge daemon not active / unreachable: honestly fail interface creation. */
        if (pReturnCode) *pReturnCode = 1;
        return NULL;
    }
    if (strncmp(pName, "SteamClient0", 12) == 0) {
        int v = atoi(pName + 11);
        if (pReturnCode) *pReturnCode = 0;
        if (v >= 21) return (void *)&g_client021_obj;
        if (v >= 19) return (void *)&g_client020_obj;
        return (void *)&g_client017_obj;
    }
    if (pReturnCode) *pReturnCode = 1;
    return NULL;
}

__declspec(dllexport) bool __cdecl Steam_BGetCallback(HSteamPipe pipe, WinCallbackMsg_t *pMsg) {
    if (!pipe || !pMsg) return false;
    EnterCriticalSection(&g_lock);
    uint8_t req[4]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req)); lsb_w_i32(&wb, pipe);
    bool has = false;
    if (rpc_locked(LSB_OP_GET_CALLBACK, req, wb.pos, &rb)) {
        has = lsb_r_u8(&rb) != 0;
        if (has) {
            HSteamUser u = lsb_r_i32(&rb);
            int32_t icb = lsb_r_i32(&rb);
            uint32_t slen = lsb_r_u32(&rb);
            if (!rb.err && slen <= rb.cap - rb.pos) {
                uint32_t wlen = repack_callback_payload(icb, rb.buf + rb.pos, slen,
                                                        g_cb_buf, sizeof(g_cb_buf));
                if (slen && !wlen) has = false;
                pMsg->m_hSteamUser = u;
                pMsg->m_iCallback = icb;
                pMsg->m_pubParam = g_cb_buf;
                pMsg->m_cubParam = (int32_t)wlen;
            } else {
                has = false;
            }
        }
    }
    LeaveCriticalSection(&g_lock);
    return has;
}

__declspec(dllexport) void __cdecl Steam_FreeLastCallback(HSteamPipe pipe) {
    (void)pipe;
    /* Daemon already freed the Linux IPC slot right after serializing into LSB_OP_GET_CALLBACK. */
}

__declspec(dllexport) bool __cdecl Steam_GetAPICallResult(HSteamPipe pipe, SteamAPICall_t hCall,
                                                          void *pCallback, int cubCallback,
                                                          int iCallbackExpected, bool *pbFailed) {
    if (pbFailed) *pbFailed = false;
    if (!pipe || !hCall || !pCallback || cubCallback <= 0) return false;
    EnterCriticalSection(&g_lock);
    uint8_t req[20]; LsbBuf wb, rb;
    lsb_w_init(&wb, req, sizeof(req));
    lsb_w_i32(&wb, pipe);
    lsb_w_u64(&wb, hCall);
    lsb_w_i32(&wb, iCallbackExpected);
    lsb_w_u32(&wb, (uint32_t)cubCallback);
    bool ok = false;
    if (rpc_locked(LSB_OP_GET_API_CALL_RESULT, req, wb.pos, &rb)) {
        ok = lsb_r_u8(&rb) != 0;
        bool fail = lsb_r_u8(&rb) != 0;
        if (pbFailed) *pbFailed = fail;
        uint32_t slen = lsb_r_u32(&rb);
        ok = ok && !rb.err && slen == rb.cap - rb.pos;
        if (ok) {
            uint8_t tmp[4096];
            if (slen < sizeof(tmp) && cubCallback <= (int)sizeof(tmp)) {
                uint32_t wlen = repack_callback_payload(iCallbackExpected, rb.buf + rb.pos, slen,
                                                        tmp, sizeof(tmp));
                ok = wlen && wlen <= (uint32_t)cubCallback;
                if (ok) {
                    memset(pCallback, 0, (size_t)cubCallback);
                    memcpy(pCallback, tmp, wlen);
                }
            } else {
                uint32_t copy = slen < (uint32_t)cubCallback ? slen : (uint32_t)cubCallback;
                memset(pCallback, 0, (size_t)cubCallback);
                memcpy(pCallback, rb.buf + rb.pos, copy);
            }
        }
    }
    LeaveCriticalSection(&g_lock);
    return ok;
}

__declspec(dllexport) void __cdecl Steam_ReleaseThreadLocalMemory(bool bThreadExit) {
    (void)bThreadExit;
}

BOOL WINAPI DllMain(HINSTANCE hinst, DWORD reason, LPVOID reserved) {
    (void)hinst; (void)reserved;
    if (reason == DLL_PROCESS_ATTACH) {
        DisableThreadLibraryCalls(hinst);
        if (!g_lock_init) {
            InitializeCriticalSection(&g_lock);
            g_lock_init = true;
        }
        init_vtables();
    } else if (reason == DLL_PROCESS_DETACH) {
        if (g_lock_init) {
            EnterCriticalSection(&g_lock);
            close_bridge_locked();
            free(g_tx_buf); g_tx_buf = NULL;
            free(g_rx_buf); g_rx_buf = NULL;
            LeaveCriticalSection(&g_lock);
        }
    }
    return TRUE;
}
