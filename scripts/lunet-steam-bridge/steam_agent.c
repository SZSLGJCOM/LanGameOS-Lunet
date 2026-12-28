/*
 * lunet-steam-agent.exe — tiny clean-room Win32 keepalive helper for Lunet's Steamworks bridge.
 *
 * When lunet-steam-bridge has verified that the user's real official ARM64 Steam client
 * (/opt/steam/linuxarm64/steamclient.so) is connected and logged in:
 *   1. Connects to 127.0.0.1:$LUNET_STEAM_BRIDGE_PORT and authenticates with $LUNET_STEAM_BRIDGE_TOKEN.
 *   2. Calls LSB_OP_PROBE_STATUS (retrying briefly while official Steam finishes logging in).
 *   3. ONLY if official Steam reports ready == 1 && active_user_id != 0:
 *      - Writes HKCU\Software\Valve\Steam\ActiveProcess:
 *          pid              = GetCurrentProcessId()   (real live Wine PID so OpenProcess succeeds!)
 *          ActiveUser       = active_user_id          (real Steam3 account ID)
 *          SteamClientDll64 = C:\Program Files (x86)\Steam\steamclient64.dll
 *          SteamClientDll   = C:\Program Files (x86)\Steam\steamclient.dll
 *          Universe         = Public
 *      - Writes HKCU\Software\Valve\Steam:
 *          SteamPath        = C:/Program Files (x86)/Steam
 *          SteamExe         = C:/Program Files (x86)/Steam/steam.exe
 *      - Touches the ready file path from argv[1] (if given) so lunet-wine proceeds immediately.
 *   4. Blocks on recv() until lunet-steam-bridge closes the socket (game/session exit),
 *      then cleans up pid=0 and exits cleanly with zero orphan Wine processes.
 */
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "protocol.h"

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

static int rpc_call(SOCKET s, uint32_t op, const void *req, uint32_t req_len,
                    void *resp, uint32_t resp_cap, uint32_t *out_len) {
    LsbHeader h = { LSB_MAGIC, op, req_len };
    if (send_all(s, &h, sizeof(h)) != 0) return -1;
    if (req_len && send_all(s, req, req_len) != 0) return -1;
    LsbHeader rh;
    if (recv_all(s, &rh, sizeof(rh)) != 0) return -1;
    if (rh.magic != LSB_MAGIC || rh.payload_len > resp_cap) return -1;
    if (rh.payload_len && recv_all(s, resp, rh.payload_len) != 0) return -1;
    if (out_len) *out_len = rh.payload_len;
    return 0;
}

static void write_reg_sz(HKEY k, const char *name, const char *val) {
    RegSetValueExA(k, name, 0, REG_SZ, (const BYTE *)val, (DWORD)(strlen(val) + 1));
}

static void write_reg_dw(HKEY k, const char *name, DWORD val) {
    RegSetValueExA(k, name, 0, REG_DWORD, (const BYTE *)&val, sizeof(val));
}

static void write_active_process(DWORD pid, DWORD active_user) {
    HKEY hk_steam = NULL, hk_ap = NULL;
    if (RegCreateKeyExA(HKEY_CURRENT_USER, "Software\\Valve\\Steam", 0, NULL, 0,
                        KEY_WRITE, NULL, &hk_steam, NULL) == ERROR_SUCCESS) {
        write_reg_sz(hk_steam, "SteamPath", "C:/Program Files (x86)/Steam");
        write_reg_sz(hk_steam, "SteamExe", "C:/Program Files (x86)/Steam/steam.exe");
        write_reg_dw(hk_steam, "RunningAppID", 0);
        RegCloseKey(hk_steam);
    }
    if (RegCreateKeyExA(HKEY_CURRENT_USER, "Software\\Valve\\Steam\\ActiveProcess", 0, NULL, 0,
                        KEY_WRITE, NULL, &hk_ap, NULL) == ERROR_SUCCESS) {
        write_reg_dw(hk_ap, "pid", pid);
        write_reg_dw(hk_ap, "ActiveUser", active_user);
        write_reg_sz(hk_ap, "SteamClientDll64", "C:\\Program Files (x86)\\Steam\\steamclient64.dll");
        write_reg_sz(hk_ap, "SteamClientDll", "C:\\Program Files (x86)\\Steam\\steamclient.dll");
        write_reg_sz(hk_ap, "Universe", "Public");
        RegCloseKey(hk_ap);
    }
}

static void touch_ready_file(const char *path, const char *content) {
    if (!path || !*path) return;
    FILE *f = fopen(path, "wb");
    if (f) {
        fputs(content, f);
        fclose(f);
    }
}

int main(int argc, char **argv) {
    const char *ready_path = (argc > 1) ? argv[1] : NULL;
    const char *port_s = getenv("LUNET_STEAM_BRIDGE_PORT");
    const char *tok = getenv("LUNET_STEAM_BRIDGE_TOKEN");
    if (!port_s || !*port_s || !tok || strlen(tok) != LSB_TOKEN_HEX_LEN) {
        touch_ready_file(ready_path, "no-env\n");
        return 1;
    }
    int port = atoi(port_s);
    if (port <= 0 || port > 65535) {
        touch_ready_file(ready_path, "bad-port\n");
        return 1;
    }

    WSADATA wsa;
    if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0) {
        touch_ready_file(ready_path, "wsa-fail\n");
        return 1;
    }

    SOCKET s = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (s == INVALID_SOCKET) {
        touch_ready_file(ready_path, "sock-fail\n");
        WSACleanup();
        return 1;
    }
    int one = 1;
    setsockopt(s, IPPROTO_TCP, TCP_NODELAY, (const char *)&one, sizeof(one));

    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons((uint16_t)port);
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);

    if (connect(s, (struct sockaddr *)&addr, sizeof(addr)) != 0) {
        closesocket(s);
        WSACleanup();
        touch_ready_file(ready_path, "conn-fail\n");
        return 1;
    }

    uint8_t resp[256];
    uint32_t rlen = 0;
    if (rpc_call(s, LSB_OP_AUTH, tok, LSB_TOKEN_HEX_LEN, resp, sizeof(resp), &rlen) != 0 ||
        rlen < 1 || resp[0] != 1) {
        closesocket(s);
        WSACleanup();
        touch_ready_file(ready_path, "auth-fail\n");
        return 1;
    }

    /* Poll official Steam readiness briefly (sidecar steam daemon may still be finishing auth). */
    uint8_t ready = 0;
    uint32_t active_user = 0;
    uint64_t steam_id = 0;
    for (int attempt = 0; attempt < 120; attempt++) {
        if (rpc_call(s, LSB_OP_PROBE_STATUS, NULL, 0, resp, sizeof(resp), &rlen) != 0) break;
        LsbBuf rb;
        lsb_r_init(&rb, resp, rlen);
        ready = lsb_r_u8(&rb);
        active_user = lsb_r_u32(&rb);
        steam_id = lsb_r_u64(&rb);
        if (ready && active_user != 0) break;
        Sleep(250);
    }

    if (!ready || active_user == 0) {
        write_active_process(0, 0);
        closesocket(s);
        WSACleanup();
        touch_ready_file(ready_path, "not-logged-in\n");
        return 2;
    }

    DWORD my_pid = GetCurrentProcessId();
    write_active_process(my_pid, active_user);
    char msg[128];
    snprintf(msg, sizeof(msg), "ok pid=%lu user=%lu steamid=%llu\n",
             (unsigned long)my_pid, (unsigned long)active_user, (unsigned long long)steam_id);
    touch_ready_file(ready_path, msg);

    /* Wait until the bridge daemon shuts down (EOF on loopback socket). */
    char drain[16];
    while (recv(s, drain, sizeof(drain), 0) > 0) {}

    write_active_process(0, 0);
    closesocket(s);
    WSACleanup();
    return 0;
}
