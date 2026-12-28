/* Native Linux contract test. Run in this directory:
 * cc -std=gnu11 -O2 -Wall -Wextra -Werror online_test.c -ldl -pthread -o /tmp/online-test
 * /tmp/online-test
 *
 * Use the real daemon worker on a private socketpair, and real PE method bodies with
 * a POSIX adapter for their WinSock and critical section calls. The only peer is a
 * local Steam ABI fixture. No Steam account, Internet access, or user files. */
#define main bridge_daemon_main
#include "bridge_daemon.c"
#undef main
#include <assert.h>
#include <stddef.h>
#include "callbacks.h"

static int fd;
static pthread_mutex_t g_lock = PTHREAD_MUTEX_INITIALIZER;
#define EnterCriticalSection pthread_mutex_lock
#define LeaveCriticalSection pthread_mutex_unlock
typedef struct { const void *vtbl; HSteamPipe pipe; HSteamUser user; } SteamObj;
static uint8_t transmit[LSB_MAX_PAYLOAD], receive[LSB_MAX_PAYLOAD];
static uint8_t *tx_ensure_locked(uint32_t size) { return size <= sizeof(transmit) ? transmit : NULL; }
static const char *pool_dup(const char *s) {
    static char copy[LSB_VALUE_CAP];
    assert(strlen(s) < sizeof(copy));
    return strcpy(copy, s);
}

static bool rpc_locked(uint32_t op, const void *request, uint32_t size, LsbBuf *reply) {
    LsbHeader hdr;
    assert(!send_reply(fd, op, request, size));
    assert(!recv_all(fd, &hdr, sizeof(hdr)));
    assert(hdr.magic == LSB_MAGIC && hdr.op == op && hdr.payload_len <= sizeof(receive));
    assert(!recv_all(fd, receive, hdr.payload_len));
    lsb_r_init(reply, receive, hdr.payload_len);
    return true;
}
#include "online_client.h"

static const uint64_t lobby = UINT64_C(0x0186000001020304);
static const uint64_t remote = UINT64_C(0x0110000100001111);
static const uint64_t call = UINT64_C(0xe111222233334444);
static const uint8_t message[] = {0xaf, 0, 1, 0, 2, 0x7f};
static char metadata[LSB_VALUE_CAP];
static char packet[LSB_PACKET_MAX];
static int invite_count, write_count, exit_count, filters;

static void filter(void *o, const char *key, const char *value, int comparison) {
    assert(o && !strcmp(key, "name") && !strcmp(value, "A") && comparison == -2);
    filters++;
}
static SteamAPICall_t list(void *o) { assert(o && filters == 1); return call; }
static SteamAPICall_t create(void *o, int type, int limit) {
    assert(o && type == 2 && limit == 6);
    return call;
}
static SteamAPICall_t join(void *o, uint64_t id) { assert(o && id == lobby); return call + 1; }
static void leave(void *o, uint64_t id) { assert(o && id == lobby); exit_count++; }
static bool invite(void *o, uint64_t id, uint64_t user) {
    assert(o && id == lobby);
    invite_count++;
    return user == remote;
}
static uint64_t at(void *o, int index) { assert(o && index == 2); return lobby; }
static uint64_t member(void *o, uint64_t id, int index) {
    assert(o && id == lobby && index == 7);
    return remote;
}
static uint64_t owner(void *o, uint64_t id) { assert(o && id == lobby); return remote; }
static bool set(void *o, uint64_t id, const char *key, const char *value) {
    assert(o && id == lobby && !strcmp(key, "name") && strlen(value) < sizeof(metadata));
    strcpy(metadata, value);
    return true;
}
static const char *get(void *o, uint64_t id, const char *key) {
    assert(o && id == lobby && !strcmp(key, "name"));
    return metadata;
}
static bool pair(void *o, uint64_t id, int i, char *key, int nk, char *value, int nv) {
    assert(o && id == lobby && i == 3 && nk > 4 && nv > 4);
    strcpy(key, "name");
    strcpy(value, "game");
    return true;
}
static bool chat(void *o, uint64_t id, const void *data, int n) {
    assert(o && id == lobby && n == sizeof(message) && !memcmp(data, message, n));
    return true;
}
static int read_chat(void *o, uint64_t id, int idx, uint64_t *who, void *data, int n, int *kind) {
    assert(o && id == lobby && idx == 5 && n == sizeof(message));
    memcpy(data, message, n);
    *who = remote;
    *kind = 1;
    return n;
}
static bool server(void *o, uint64_t id, uint32_t *ip, uint16_t *port, uint64_t *sid) {
    assert(o && id == lobby);
    *ip = 0xc0000203;
    *port = 54321;
    *sid = remote;
    return true;
}
static bool send_packet(void *o, uint64_t id, const void *data, uint32_t n, int mode, int channel) {
    assert(o && id == remote && n == sizeof(packet) && mode == 2 && channel == 99);
    assert(!memcmp(data, packet, n));
    return true;
}
static bool available(void *o, uint32_t *n, int channel) {
    assert(o && channel == 99);
    *n = sizeof(packet);
    return true;
}
static bool read_packet(void *o, void *data, uint32_t capacity, uint32_t *size, uint64_t *who, int ch) {
    assert(o && ch == 99);
    if (capacity < sizeof(packet)) return false;
    *size = sizeof(packet);
    *who = remote;
    memcpy(data, packet, *size);
    return true;
}
static bool user(void *o, uint64_t id) { assert(o && id == remote); return true; }
static bool state(void *o, uint64_t id, PeerState *s) {
    assert(o && id == remote);
    s->active = 1;
    s->port = 54321;
    return true;
}
static bool write_cloud(void *o, const char *name, const void *buf, int len) {
    assert(o && !strcmp(name, "save") && len == 2 && !memcmp(buf, "ok", 2));
    write_count++;
    return true;
}
static void *matchmaking(void *o, int u, int p, const char *ver) {
    assert(o && p == 42 && !strcmp(ver, "SteamMatchMaking009"));
    static LobbyTable table = {
        .filter_text=filter, .list=list, .at=at, .create=create, .join=join, .leave=leave,
        .invite=invite, .member_at=member, .owner=owner, .set_data=set, .get_data=get,
        .data_at=pair, .send_chat=chat, .read_chat=read_chat, .get_server=server
    };
    static LobbyTable *instance = &table;
    return u == 9 ? &instance : NULL;
}
static void *networking(void *o, int u, int p, const char *ver) {
    assert(o && u == 9 && p == 42 && !strcmp(ver, "SteamNetworking006"));
    static PeerTable table = {
        .send=send_packet, .available=available, .read=read_packet,
        .accept=user, .close=user, .state=state
    };
    static PeerTable *instance = &table;
    return &instance;
}
static void *storage(void *o, int u, int p, const char *ver) {
    assert(o && u == 9 && p == 42 && !strcmp(ver, "STEAMREMOTESTORAGE_INTERFACE_VERSION016"));
    static LinuxISteamRemoteStorage016Vtbl table = {.FileWrite=write_cloud};
    static LinuxISteamRemoteStorage016 instance = {&table};
    return &instance;
}
static bool completed(int pipe, SteamAPICall_t handle, void *out, int size, int cb, bool *failed) {
    assert(pipe == 42 && handle == call && cb == 513 && size == 12);
    int32_t result = 1;
    memcpy(out, &result, 4);
    memcpy((uint8_t *)out + 4, &lobby, 8);
    *failed = false;
    return true;
}

static void test_lobby(void) {
    /* ABI slot checks are independent of the opcode enum. */
    assert(online_table("SteamMatchMaking009") == g_lobby009);
    assert(!online_table("SteamMatchMaking008"));
    assert(g_lobby009[4] == mm_list && g_lobby009[12] == mm_at && g_lobby009[13] == mm_create);
    assert(g_lobby009[18] == mm_member_at && g_lobby009[26] == mm_send_chat && g_lobby009[35] == mm_owner);
    assert(offsetof(LobbyTable, owner) == 35 * sizeof(void *));
    SteamObj obj = {g_lobby009, 42, 9};
    mm_filter_text(&obj, "name", "A", -2);
    assert(mm_list(&obj) == call);
    uint64_t id = 0;
    assert(mm_at(&obj, &id, 2) == &id && id == lobby);
    assert(mm_create(&obj, 2, 6) == call);
    assert(mm_join(&obj, lobby) == call + 1);
    assert(mm_member_at(&obj, &id, lobby, 7) == &id && id == remote);
    assert(mm_owner(&obj, &id, lobby) == &id && id == remote);
    assert(mm_invite(&obj, lobby, remote));
    assert(!mm_invite(&obj, lobby, remote + 1));
    char value[8194];
    memset(value, 'a', sizeof(value));
    value[8193] = 0;
    assert(!mm_set_data(&obj, lobby, "name", value));
    value[8192] = 0;
    assert(mm_set_data(&obj, lobby, "name", value));
    assert(!strcmp(mm_get_data(&obj, lobby, "name"), value));
    char key[5] = "old", text[5] = "old";
    assert(!mm_data_at(&obj, lobby, 3, key, 5, text, 4));
    assert(!strcmp(key, "old") && !strcmp(text, "old"));
    assert(mm_data_at(&obj, lobby, 3, key, 5, text, 5));
    assert(!strcmp(key, "name") && !strcmp(text, "game"));
    assert(!mm_send_chat(&obj, lobby, message, 4097));
    assert(mm_send_chat(&obj, lobby, message, sizeof(message)));
    uint8_t buffer[sizeof(message)];
    int kind = 0;
    assert(mm_read_chat(&obj, lobby, 5, &id, buffer, sizeof(buffer), &kind) == sizeof(buffer));
    assert(kind == 1 && id == remote && !memcmp(buffer, message, sizeof(buffer)));
    uint16_t port;
    uint32_t ip;
    assert(mm_get_server(&obj, lobby, &ip, &port, &id));
    assert(ip == 0xc0000203 && port == 54321 && id == remote);
    mm_leave(&obj, lobby);
    obj.user = 19; /* No official interface available. */
    assert(!mm_create(&obj, 2, 6) && !mm_invite(&obj, lobby, remote));
    OnlineRequest bad = {.user=9, .pipe=42, .method=MM_INVITE, .id=lobby, .peer=remote};
    LsbBuf reply;
    rpc_locked(LSB_OP_LOBBY, &bad, sizeof(bad)-1, &reply);
    assert(!reply.cap);
    bad.payload_bytes = UINT32_MAX;
    rpc_locked(LSB_OP_LOBBY, &bad, sizeof(bad), &reply);
    assert(!reply.cap);
}

static void test_callbacks(void) {
    uint8_t data[64] = {0}, output[64];
    LsbBuf req, reply;
    lsb_w_init(&req, data, sizeof(data));
    lsb_w_i32(&req, 42);
    lsb_w_u64(&req, call);
    lsb_w_i32(&req, 513);
    lsb_w_u32(&req, 16);
    rpc_locked(LSB_OP_GET_API_CALL_RESULT, data, req.pos, &reply);
    assert(lsb_r_u8(&reply) == 1 && lsb_r_u8(&reply) == 0);
    assert(lsb_r_u32(&reply) == 12);
    uint8_t *raw = reply.buf + reply.pos;
    assert(repack_callback_payload(513, raw, 12, output, sizeof(output)) == 16);
    uint64_t id;
    memcpy(&id, output+8, 8);
    assert(id == lobby && output[0] == 1 && !output[4] && !output[7]);
    assert(!repack_callback_payload(513, raw, 11, output, sizeof(output)));
    struct { uint64_t handle; uint32_t callback, n; } done = {call, 513, 12};
    assert(repack_callback_payload(703, (uint8_t *)&done, 16, output, sizeof(output)) == 16);
    memcpy(&done, output, 16);
    assert(done.n == 16 && done.handle == call);
    /* P2PSessionConnectFail_t keeps the sender and error byte at the same offsets,
     * but Windows consumers expect 16 bytes, including trailing padding. */
    memset(data, 0, 12);
    memcpy(data, &remote, sizeof(remote));
    data[8] = 4;
    assert(repack_callback_payload(1203, data, 12, output, sizeof(output)) == 16);
    assert(!memcmp(output, data, 9) && !output[15]);
    for (int cb = 504; cb <= 506; ++cb) {
        int n = cb == 506 ? 28 : 20;
        memset(data, 123, n);
        assert(repack_callback_payload(cb, data, n, output, sizeof(output)) == (unsigned)n+4);
        assert(!memcmp(output, data, n) && !output[n] && !output[n+3]);
    }
}

static void test_packets(void) {
    assert(online_table("SteamNetworking005") == g_networking006);
    assert(online_table("SteamNetworking006") == g_networking006);
    assert(!online_table("SteamNetworkingSockets012"));
    SteamObj obj = {g_networking006, 42, 9};
    assert(g_networking006[0] == net_send && g_networking006[2] == net_read);
    assert(net_accept(&obj, remote));
    for (unsigned i = 0; i < sizeof(packet); ++i) packet[i] = (char)i;
    assert(!net_send(&obj, remote, packet, sizeof(packet)+1, 2, 99));
    assert(!net_send(&obj, remote, packet, sizeof(packet), 9, 99));
    assert(net_send(&obj, remote, packet, sizeof(packet), 2, 99));
    uint32_t n = 0;
    assert(net_available(&obj, &n, 99) && n == sizeof(packet));
    static uint8_t result[sizeof(packet)];
    uint64_t sender = 0;
    assert(!net_read(&obj, result, 1, &n, &sender, 99));
    assert(!n && !sender);
    assert(net_read(&obj, result, sizeof(result), &n, &sender, 99));
    assert(n == sizeof(packet) && sender == remote && !memcmp(packet, result, n));
    PeerState st;
    assert(net_state(&obj, remote, &st) && st.active && st.port == 54321);
    assert(net_close(&obj, remote));
}

static void test_storage(void) {
    char name[550];
    memset(name, 's', sizeof(name));
    memcpy(name, "save", 4);
    for (int i = 0; i < 4; ++i) {
        uint32_t n = i == 0 ? 512 : i == 1 ? 6 : 4;
        if (i == 1) name[4] = 0;
        uint8_t payload[600];
        LsbBuf req, rep;
        lsb_w_init(&req, payload, sizeof(payload));
        lsb_w_i32(&req, 42); lsb_w_i32(&req, 9);
        lsb_w_u32(&req, n); lsb_w_bytes(&req, name, n);
        lsb_w_u32(&req, i == 2 ? 1 : 2); lsb_w_bytes(&req, "ok", 2);
        rpc_locked(LSB_OP_RS_FILE_WRITE, payload, req.pos, &rep);
        assert((lsb_r_u8(&rep) != 0) == (i == 3));
    }
}

int main(void) {
    int fds[2];
    assert(!socketpair(AF_UNIX, SOCK_STREAM, 0, fds));
    fd = fds[0];
    assert(!gen_random_token(g_token));
    LinuxISteamClientVtbl table = {
        .GetISteamMatchmaking=matchmaking, .GetISteamNetworking=networking, .GetISteamRemoteStorage=storage
    };
    LinuxISteamClient client = {&table};
    g_client = &client;
    g_GetAPICallResult = completed;
    pthread_t worker;
    assert(!pthread_create(&worker, NULL, client_thread, (void *)(intptr_t)fds[1]));
    LsbBuf reply;
    rpc_locked(LSB_OP_AUTH, g_token, LSB_TOKEN_HEX_LEN, &reply);
    assert(lsb_r_u8(&reply) == 1);
    test_lobby();
    test_callbacks();
    test_packets();
    test_storage();
    close(fd);
    assert(!pthread_join(worker, NULL));
    assert(exit_count == 1 && invite_count == 2 && write_count == 1);
    puts("Steam lobby, API callbacks, P2P and cloud RPC checks passed");
    return 0;
}
