/* Included by the PE client. All requests use the authenticated loopback connection.
 * Copy response data while g_lock is held: the next RPC may resize g_rx_buf. */
#include "online.h"

static OnlineReply online_call(uint32_t op, SteamObj *obj, OnlineRequest q,
                               const char *key, const char *value, const void *payload,
                               void *dst, uint32_t capacity) {
    const OnlineReply failure = {0};
    if (q.payload_bytes > LSB_PACKET_MAX || (q.payload_bytes && !payload)) return failure;
    q.pipe = obj->pipe;
    q.user = obj->user;
    q.key_bytes = key ? (uint32_t)strnlen(key, LSB_KEY_CAP) + 1 : 0;
    q.value_bytes = value ? (uint32_t)strnlen(value, LSB_VALUE_CAP) + 1 : 0;
    if (q.key_bytes > LSB_KEY_CAP || q.value_bytes > LSB_VALUE_CAP) return failure;
    uint32_t size = sizeof(q) + q.key_bytes + q.value_bytes + q.payload_bytes;
    OnlineReply r = {0};
    EnterCriticalSection(&g_lock);
    uint8_t *tx = tx_ensure_locked(size);
    if (tx) {
        LsbBuf wb, rb;
        lsb_w_init(&wb, tx, size);
        lsb_w_bytes(&wb, &q, sizeof(q));
        lsb_w_bytes(&wb, key, q.key_bytes);
        lsb_w_bytes(&wb, value, q.value_bytes);
        lsb_w_bytes(&wb, payload, q.payload_bytes);
        if (!wb.err && rpc_locked(op, tx, wb.pos, &rb)) {
            lsb_r_bytes(&rb, &r, sizeof(r));
            if (rb.err || r.bytes != rb.cap - rb.pos || r.bytes > capacity) r = failure;
            else if (r.bytes) memcpy(dst, rb.buf + rb.pos, r.bytes);
        }
    }
    LeaveCriticalSection(&g_lock);
    return r;
}

static uint64_t lobby_scalar(void *self, OnlineRequest q) {
    return online_call(LSB_OP_LOBBY, self, q, NULL, NULL, NULL, NULL, 0).result;
}

static bool lobby_set(void *self, OnlineRequest q, const char *key, const char *value) {
    return online_call(LSB_OP_LOBBY, self, q, key, value, NULL, NULL, 0).result != 0;
}

static const char *lobby_string(void *self, OnlineRequest q, const char *key) {
    char value[LSB_VALUE_CAP];
    OnlineReply r = online_call(LSB_OP_LOBBY, self, q, key, NULL, NULL, value, sizeof(value));
    if (!r.result || !online_string(value, r.bytes)) return "";
    EnterCriticalSection(&g_lock);
    const char *copy = pool_dup(value);
    LeaveCriticalSection(&g_lock);
    return copy;
}

/* CSteamID returns use a caller-provided destination (RDX) on Windows x64,
 * unlike SteamAPICall_t which returns a plain 64-bit integer in RAX. */
static uint64_t *lobby_id(void *self, uint64_t *out, OnlineRequest q) {
    if (out) *out = lobby_scalar(self, q);
    return out;
}

static SteamAPICall_t mm_list(void *s) {
    return lobby_scalar(s, (OnlineRequest){.method=MM_LIST});
}
static void mm_filter_text(void *s, const char *key, const char *value, int comparison) {
    lobby_set(s, (OnlineRequest){.method=MM_FILTER_TEXT, .a=comparison}, key, value);
}
static void mm_filter_number(void *s, const char *key, int n, int comparison) {
    lobby_set(s, (OnlineRequest){.method=MM_FILTER_NUMBER, .a=n, .b=comparison}, key, NULL);
}
static void mm_filter_near(void *s, const char *key, int n) {
    lobby_set(s, (OnlineRequest){.method=MM_FILTER_NEAR, .a=n}, key, NULL);
}
static void mm_filter_slots(void *s, int slots) {
    lobby_scalar(s, (OnlineRequest){.method=MM_FILTER_SLOTS, .a=slots});
}
static void mm_filter_distance(void *s, int distance) {
    lobby_scalar(s, (OnlineRequest){.method=MM_FILTER_DISTANCE, .a=distance});
}
static void mm_filter_count(void *s, int count) {
    lobby_scalar(s, (OnlineRequest){.method=MM_FILTER_COUNT, .a=count});
}
static void mm_filter_members(void *s, uint64_t id) {
    lobby_scalar(s, (OnlineRequest){.method=MM_FILTER_MEMBERS, .id=id});
}
static uint64_t *mm_at(void *s, uint64_t *out, int index) {
    return lobby_id(s, out, (OnlineRequest){.method=MM_AT, .a=index});
}
static SteamAPICall_t mm_create(void *s, int type, int limit) {
    return lobby_scalar(s, (OnlineRequest){.method=MM_CREATE, .a=type, .b=limit});
}
static SteamAPICall_t mm_join(void *s, uint64_t id) {
    return lobby_scalar(s, (OnlineRequest){.method=MM_JOIN, .id=id});
}
static void mm_leave(void *s, uint64_t id) {
    lobby_scalar(s, (OnlineRequest){.method=MM_LEAVE, .id=id});
}
static bool mm_invite(void *s, uint64_t id, uint64_t peer) {
    return lobby_scalar(s, (OnlineRequest){.method=MM_INVITE, .id=id, .peer=peer}) != 0;
}
static int mm_member_count(void *s, uint64_t id) {
    return (int)lobby_scalar(s, (OnlineRequest){.method=MM_MEMBER_COUNT, .id=id});
}
static uint64_t *mm_member_at(void *s, uint64_t *out, uint64_t id, int index) {
    return lobby_id(s, out, (OnlineRequest){.method=MM_MEMBER_AT, .id=id, .a=index});
}
static const char *mm_get_data(void *s, uint64_t id, const char *key) {
    return lobby_string(s, (OnlineRequest){.method=MM_GET_DATA, .id=id}, key);
}
static bool mm_set_data(void *s, uint64_t id, const char *key, const char *value) {
    return lobby_set(s, (OnlineRequest){.method=MM_SET_DATA, .id=id}, key, value);
}
static int mm_data_count(void *s, uint64_t id) {
    return (int)lobby_scalar(s, (OnlineRequest){.method=MM_DATA_COUNT, .id=id});
}
static bool mm_data_at(void *s, uint64_t id, int index, char *key, int key_cap, char *value, int value_cap) {
    if (!key || !value || key_cap < 1 || value_cap < 1) return false;
    char data[LSB_KEY_CAP + LSB_VALUE_CAP];
    OnlineRequest q = {.method=MM_DATA_AT, .id=id, .a=index};
    OnlineReply r = online_call(LSB_OP_LOBBY, s, q, NULL, NULL, NULL, data, sizeof(data));
    uint32_t nk = r.detail;
    if (!r.result || nk >= r.bytes || nk > (uint32_t)key_cap ||
        r.bytes - nk > (uint32_t)value_cap || !online_string(data, nk) ||
        !online_string(data + nk, r.bytes - nk)) return false;
    memcpy(key, data, nk);
    memcpy(value, data + nk, r.bytes - nk);
    return true;
}
static bool mm_delete_data(void *s, uint64_t id, const char *key) {
    return lobby_set(s, (OnlineRequest){.method=MM_DELETE_DATA, .id=id}, key, NULL);
}
static const char *mm_get_member_data(void *s, uint64_t id, uint64_t peer, const char *key) {
    return lobby_string(s, (OnlineRequest){.method=MM_GET_MEMBER_DATA, .id=id, .peer=peer}, key);
}
static void mm_set_member_data(void *s, uint64_t id, const char *key, const char *value) {
    lobby_set(s, (OnlineRequest){.method=MM_SET_MEMBER_DATA, .id=id}, key, value);
}
static bool mm_send_chat(void *s, uint64_t id, const void *data, int size) {
    if (size <= 0 || (uint32_t)size > LSB_CHAT_MAX) return false;
    OnlineRequest q = {.method=MM_SEND_CHAT, .id=id, .payload_bytes=(uint32_t)size};
    return online_call(LSB_OP_LOBBY, s, q, NULL, NULL, data, NULL, 0).result != 0;
}
static int mm_read_chat(void *s, uint64_t id, int index, uint64_t *sender, void *data, int size, int *kind) {
    if (!data || size <= 0) return 0;
    OnlineRequest q = {.method=MM_READ_CHAT, .id=id, .a=index,
                       .b=(uint32_t)size > LSB_CHAT_MAX ? (int)LSB_CHAT_MAX : size};
    OnlineReply r = online_call(LSB_OP_LOBBY, s, q, NULL, NULL, NULL, data, (uint32_t)q.b);
    if (!r.result || r.result != r.bytes) return 0;
    if (sender) *sender = r.peer;
    if (kind) *kind = (int)r.detail;
    return (int)r.result;
}
static bool mm_refresh(void *s, uint64_t id) {
    return lobby_scalar(s, (OnlineRequest){.method=MM_REFRESH, .id=id}) != 0;
}
static void mm_set_server(void *s, uint64_t id, uint32_t ip, uint16_t port, uint64_t server) {
    lobby_scalar(s, (OnlineRequest){.method=MM_SET_SERVER, .id=id, .a=(int32_t)ip, .b=port, .peer=server});
}
static bool mm_get_server(void *s, uint64_t id, uint32_t *ip, uint16_t *port, uint64_t *server) {
    uint16_t number;
    OnlineRequest q = {.method=MM_GET_SERVER, .id=id};
    OnlineReply r = online_call(LSB_OP_LOBBY, s, q, NULL, NULL, NULL, &number, sizeof(number));
    if (!r.result || r.bytes != sizeof(number)) return false;
    if (ip) *ip = r.detail;
    if (port) *port = number;
    if (server) *server = r.peer;
    return true;
}
static bool mm_set_limit(void *s, uint64_t id, int limit) {
    return lobby_scalar(s, (OnlineRequest){.method=MM_SET_LIMIT, .id=id, .a=limit}) != 0;
}
static int mm_get_limit(void *s, uint64_t id) {
    return (int)lobby_scalar(s, (OnlineRequest){.method=MM_GET_LIMIT, .id=id});
}
static bool mm_set_type(void *s, uint64_t id, int type) {
    return lobby_scalar(s, (OnlineRequest){.method=MM_SET_TYPE, .id=id, .a=type}) != 0;
}
static bool mm_joinable(void *s, uint64_t id, bool enabled) {
    return lobby_scalar(s, (OnlineRequest){.method=MM_JOINABLE, .id=id, .a=enabled}) != 0;
}
static uint64_t *mm_owner(void *s, uint64_t *out, uint64_t id) {
    return lobby_id(s, out, (OnlineRequest){.method=MM_OWNER, .id=id});
}
static bool mm_set_owner(void *s, uint64_t id, uint64_t peer) {
    return lobby_scalar(s, (OnlineRequest){.method=MM_SET_OWNER, .id=id, .peer=peer}) != 0;
}
static bool mm_link(void *s, uint64_t id, uint64_t other) {
    return lobby_scalar(s, (OnlineRequest){.method=MM_LINK, .id=id, .peer=other}) != 0;
}

static bool net_send(void *s, uint64_t peer, const void *data, uint32_t n, int mode, int channel) {
    OnlineRequest q = {.method=NET_SEND, .id=peer, .a=mode, .b=channel, .payload_bytes=n};
    return online_call(LSB_OP_P2P, s, q, NULL, NULL, data, NULL, 0).result != 0;
}
static bool net_available(void *s, uint32_t *size, int channel) {
    OnlineRequest q = {.method=NET_AVAILABLE, .a=channel};
    OnlineReply r = online_call(LSB_OP_P2P, s, q, NULL, NULL, NULL, NULL, 0);
    if (size) *size = r.result ? r.detail : 0;
    return r.result != 0;
}
static bool net_read(void *s, void *data, uint32_t size, uint32_t *count, uint64_t *sender, int channel) {
    if (!data || !size || !count || !sender) return false;
    uint32_t cap = size > LSB_PACKET_MAX ? LSB_PACKET_MAX : size;
    OnlineRequest q = {.method=NET_READ, .a=(int32_t)cap, .b=channel};
    OnlineReply r = online_call(LSB_OP_P2P, s, q, NULL, NULL, NULL, data, cap);
    *count = r.result ? r.bytes : 0;
    if (r.result) *sender = r.peer;
    return r.result != 0;
}
static bool net_accept(void *s, uint64_t peer) {
    OnlineRequest q = {.method=NET_ACCEPT, .id=peer};
    return online_call(LSB_OP_P2P, s, q, NULL, NULL, NULL, NULL, 0).result != 0;
}
static bool net_close(void *s, uint64_t peer) {
    OnlineRequest q = {.method=NET_CLOSE, .id=peer};
    return online_call(LSB_OP_P2P, s, q, NULL, NULL, NULL, NULL, 0).result != 0;
}
static bool net_close_channel(void *s, uint64_t peer, int channel) {
    OnlineRequest q = {.method=NET_CLOSE_CHANNEL, .id=peer, .a=channel};
    return online_call(LSB_OP_P2P, s, q, NULL, NULL, NULL, NULL, 0).result != 0;
}
static bool net_state(void *s, uint64_t peer, PeerState *state) {
    if (!state) return false;
    OnlineRequest q = {.method=NET_STATE, .id=peer};
    OnlineReply r = online_call(LSB_OP_P2P, s, q, NULL, NULL, NULL, state, sizeof(*state));
    return r.result && r.bytes == sizeof(*state);
}
static bool net_relay(void *s, bool allow) {
    OnlineRequest q = {.method=NET_RELAY, .a=allow};
    return online_call(LSB_OP_P2P, s, q, NULL, NULL, NULL, NULL, 0).result != 0;
}

static void *g_lobby009[64] = {
    [MM_LIST]=mm_list, [MM_FILTER_TEXT]=mm_filter_text, [MM_FILTER_NUMBER]=mm_filter_number,
    [MM_FILTER_NEAR]=mm_filter_near, [MM_FILTER_SLOTS]=mm_filter_slots,
    [MM_FILTER_DISTANCE]=mm_filter_distance, [MM_FILTER_COUNT]=mm_filter_count,
    [MM_FILTER_MEMBERS]=mm_filter_members, [MM_AT]=mm_at, [MM_CREATE]=mm_create,
    [MM_JOIN]=mm_join, [MM_LEAVE]=mm_leave, [MM_INVITE]=mm_invite,
    [MM_MEMBER_COUNT]=mm_member_count, [MM_MEMBER_AT]=mm_member_at, [MM_GET_DATA]=mm_get_data,
    [MM_SET_DATA]=mm_set_data, [MM_DATA_COUNT]=mm_data_count, [MM_DATA_AT]=mm_data_at,
    [MM_DELETE_DATA]=mm_delete_data, [MM_GET_MEMBER_DATA]=mm_get_member_data,
    [MM_SET_MEMBER_DATA]=mm_set_member_data, [MM_SEND_CHAT]=mm_send_chat,
    [MM_READ_CHAT]=mm_read_chat, [MM_REFRESH]=mm_refresh, [MM_SET_SERVER]=mm_set_server,
    [MM_GET_SERVER]=mm_get_server, [MM_SET_LIMIT]=mm_set_limit, [MM_GET_LIMIT]=mm_get_limit,
    [MM_SET_TYPE]=mm_set_type, [MM_JOINABLE]=mm_joinable, [MM_OWNER]=mm_owner,
    [MM_SET_OWNER]=mm_set_owner, [MM_LINK]=mm_link
};
static void *g_networking006[64] = {
    [NET_SEND]=net_send, [NET_AVAILABLE]=net_available, [NET_READ]=net_read,
    [NET_ACCEPT]=net_accept, [NET_CLOSE]=net_close, [NET_CLOSE_CHANNEL]=net_close_channel,
    [NET_STATE]=net_state, [NET_RELAY]=net_relay
};

static void **online_table(const char *version) {
    if (strcmp(version, LSB_MM_INTERFACE) == 0) return g_lobby009;
    /* The eight P2P methods have identical signatures and order in 005/006.
     * The obsolete socket API beyond this prefix has a different IP ABI. */
    if (!strcmp(version, LSB_NET_INTERFACE) || !strcmp(version, "SteamNetworking005"))
        return g_networking006;
    return NULL;
}
