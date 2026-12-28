/* Included by bridge_daemon.c under the same authenticated RPC and Steam serialization lock. */
#include "online.h"

/* CSteamID is passed and returned in one register on AArch64. */
typedef struct {
    void *favorites[4];
    SteamAPICall_t (*list)(void *);
    void (*filter_text)(void *, const char *, const char *, int);
    void (*filter_number)(void *, const char *, int, int);
    void (*filter_near)(void *, const char *, int);
    void (*filter_slots)(void *, int);
    void (*filter_distance)(void *, int);
    void (*filter_count)(void *, int);
    void (*filter_members)(void *, uint64_t);
    uint64_t (*at)(void *, int);
    SteamAPICall_t (*create)(void *, int, int);
    SteamAPICall_t (*join)(void *, uint64_t);
    void (*leave)(void *, uint64_t);
    bool (*invite)(void *, uint64_t, uint64_t);
    int (*member_count)(void *, uint64_t);
    uint64_t (*member_at)(void *, uint64_t, int);
    const char *(*get_data)(void *, uint64_t, const char *);
    bool (*set_data)(void *, uint64_t, const char *, const char *);
    int (*data_count)(void *, uint64_t);
    bool (*data_at)(void *, uint64_t, int, char *, int, char *, int);
    bool (*delete_data)(void *, uint64_t, const char *);
    const char *(*get_member_data)(void *, uint64_t, uint64_t, const char *);
    void (*set_member_data)(void *, uint64_t, const char *, const char *);
    bool (*send_chat)(void *, uint64_t, const void *, int);
    int (*read_chat)(void *, uint64_t, int, uint64_t *, void *, int, int *);
    bool (*refresh)(void *, uint64_t);
    void (*set_server)(void *, uint64_t, uint32_t, uint16_t, uint64_t);
    bool (*get_server)(void *, uint64_t, uint32_t *, uint16_t *, uint64_t *);
    bool (*set_limit)(void *, uint64_t, int);
    int (*get_limit)(void *, uint64_t);
    bool (*set_type)(void *, uint64_t, int);
    bool (*joinable)(void *, uint64_t, bool);
    uint64_t (*owner)(void *, uint64_t);
    bool (*set_owner)(void *, uint64_t, uint64_t);
    bool (*link)(void *, uint64_t, uint64_t);
} LobbyTable;

typedef struct {
    bool (*send)(void *, uint64_t, const void *, uint32_t, int, int);
    bool (*available)(void *, uint32_t *, int);
    bool (*read)(void *, void *, uint32_t, uint32_t *, uint64_t *, int);
    bool (*accept)(void *, uint64_t);
    bool (*close)(void *, uint64_t);
    bool (*close_channel)(void *, uint64_t, int);
    bool (*state)(void *, uint64_t, PeerState *);
    bool (*relay)(void *, bool);
} PeerTable;

static bool lobby_request_valid(const OnlineRequest *q) {
    bool key = false, value = false;
    if (q->method < MM_LIST || q->method > MM_LINK) return false;
    switch (q->method) {
    case MM_FILTER_TEXT: case MM_SET_DATA: case MM_SET_MEMBER_DATA:
        key = value = true;
        break;
    case MM_FILTER_NUMBER: case MM_FILTER_NEAR: case MM_GET_DATA:
    case MM_DELETE_DATA: case MM_GET_MEMBER_DATA:
        key = true;
        break;
    case MM_SET_SERVER:
        if ((uint32_t)q->b > UINT16_MAX) return false;
        break;
    case MM_JOINABLE:
        if ((uint32_t)q->a > 1) return false;
        break;
    case MM_SEND_CHAT:
        if (!q->payload_bytes || q->payload_bytes > LSB_CHAT_MAX) return false;
        break;
    case MM_READ_CHAT:
        if (q->b <= 0 || (uint32_t)q->b > LSB_CHAT_MAX) return false;
        break;
    default: break;
    }
    return key == (q->key_bytes != 0) && value == (q->value_bytes != 0)
        && (!key || q->key_bytes > 1) && (q->method == MM_SEND_CHAT || !q->payload_bytes);
}

static void lobby_dispatch(const OnlineRequest *q, const char *key, const char *value,
                           const void *payload, OnlineReply *r, uint8_t *out) {
    if (!lobby_request_valid(q)) return;
    struct { LobbyTable *v; } *mm = g_client->v->GetISteamMatchmaking(
        g_client, q->user, q->pipe, LSB_MM_INTERFACE);
    if (!mm) return;
    LobbyTable *v = mm->v;
    const uint64_t id = q->id;
    switch (q->method) {
    case MM_LIST: r->result = v->list(mm); break;
    case MM_FILTER_TEXT: v->filter_text(mm, key, value, q->a); break;
    case MM_FILTER_NUMBER: v->filter_number(mm, key, q->a, q->b); break;
    case MM_FILTER_NEAR: v->filter_near(mm, key, q->a); break;
    case MM_FILTER_SLOTS: v->filter_slots(mm, q->a); break;
    case MM_FILTER_DISTANCE: v->filter_distance(mm, q->a); break;
    case MM_FILTER_COUNT: v->filter_count(mm, q->a); break;
    case MM_FILTER_MEMBERS: v->filter_members(mm, id); break;
    case MM_AT: r->result = v->at(mm, q->a); break;
    case MM_CREATE: r->result = v->create(mm, q->a, q->b); break;
    case MM_JOIN: r->result = v->join(mm, id); break;
    case MM_LEAVE: v->leave(mm, id); break;
    case MM_INVITE: r->result = v->invite(mm, id, q->peer); break;
    case MM_MEMBER_COUNT: r->result = v->member_count(mm, id); break;
    case MM_MEMBER_AT: r->result = v->member_at(mm, id, q->a); break;
    case MM_GET_DATA: case MM_GET_MEMBER_DATA: {
        const char *s = q->method == MM_GET_DATA ? v->get_data(mm, id, key)
                                                 : v->get_member_data(mm, id, q->peer, key);
        if (!s) return;
        size_t n = strnlen(s, LSB_VALUE_CAP);
        if (n == LSB_VALUE_CAP) return;
        r->result = 1;
        r->bytes = (uint32_t)n + 1;
        memcpy(out, s, r->bytes);
        break;
    }
    case MM_SET_DATA: r->result = v->set_data(mm, id, key, value); break;
    case MM_DATA_COUNT: r->result = v->data_count(mm, id); break;
    case MM_DATA_AT: {
        char k[LSB_KEY_CAP] = {0}, val[LSB_VALUE_CAP] = {0};
        if (!v->data_at(mm, id, q->a, k, sizeof(k), val, sizeof(val))) return;
        size_t nk = strnlen(k, sizeof(k)), nv = strnlen(val, sizeof(val));
        if (nk == sizeof(k) || nv == sizeof(val)) return;
        r->result = 1;
        r->detail = (uint32_t)nk + 1;
        r->bytes = r->detail + (uint32_t)nv + 1;
        memcpy(out, k, r->detail);
        memcpy(out + r->detail, val, nv + 1);
        break;
    }
    case MM_DELETE_DATA: r->result = v->delete_data(mm, id, key); break;
    case MM_SET_MEMBER_DATA: v->set_member_data(mm, id, key, value); break;
    case MM_SEND_CHAT: r->result = v->send_chat(mm, id, payload, (int)q->payload_bytes); break;
    case MM_READ_CHAT: {
        int kind = 0;
        int n = v->read_chat(mm, id, q->a, &r->peer, out, q->b, &kind);
        if (n < 0 || n > q->b) return;
        r->result = r->bytes = (uint32_t)n;
        r->detail = (uint32_t)kind;
        break;
    }
    case MM_REFRESH: r->result = v->refresh(mm, id); break;
    case MM_SET_SERVER: v->set_server(mm, id, (uint32_t)q->a, (uint16_t)q->b, q->peer); break;
    case MM_GET_SERVER: {
        uint16_t port = 0;
        if (!v->get_server(mm, id, &r->detail, &port, &r->peer)) return;
        r->result = 1;
        r->bytes = sizeof(port);
        memcpy(out, &port, sizeof(port));
        break;
    }
    case MM_SET_LIMIT: r->result = v->set_limit(mm, id, q->a); break;
    case MM_GET_LIMIT: r->result = v->get_limit(mm, id); break;
    case MM_SET_TYPE: r->result = v->set_type(mm, id, q->a); break;
    case MM_JOINABLE: r->result = v->joinable(mm, id, q->a != 0); break;
    case MM_OWNER: r->result = v->owner(mm, id); break;
    case MM_SET_OWNER: r->result = v->set_owner(mm, id, q->peer); break;
    case MM_LINK: r->result = v->link(mm, id, q->peer); break;
    }
}

static void peer_dispatch(const OnlineRequest *q, const void *payload, OnlineReply *r,
                          uint8_t *out, uint32_t capacity) {
    if (q->key_bytes || q->value_bytes || q->method > NET_RELAY) return;
    if (q->method == NET_SEND) {
        if ((uint32_t)q->a > 3 || !q->payload_bytes) return;
    } else if (q->payload_bytes) return;
    struct { PeerTable *v; } *net = g_client->v->GetISteamNetworking(
        g_client, q->user, q->pipe, LSB_NET_INTERFACE);
    if (!net) return;
    PeerTable *v = net->v;
    switch (q->method) {
    case NET_SEND: r->result = v->send(net, q->id, payload, q->payload_bytes, q->a, q->b); break;
    case NET_AVAILABLE: r->result = v->available(net, &r->detail, q->a); break;
    case NET_READ: {
        if (q->a <= 0 || (uint32_t)q->a > capacity || (uint32_t)q->a > LSB_PACKET_MAX) return;
        uint32_t n = 0;
        if (!v->read(net, out, (uint32_t)q->a, &n, &r->peer, q->b) || n > (uint32_t)q->a) return;
        r->result = 1;
        r->bytes = n;
        break;
    }
    case NET_ACCEPT: r->result = v->accept(net, q->id); break;
    case NET_CLOSE: r->result = v->close(net, q->id); break;
    case NET_CLOSE_CHANNEL: r->result = v->close_channel(net, q->id, q->a); break;
    case NET_STATE: {
        PeerState state = {0};
        if (!v->state(net, q->id, &state)) return;
        r->result = 1;
        r->bytes = sizeof(state);
        memcpy(out, &state, sizeof(state));
        break;
    }
    case NET_RELAY:
        if ((uint32_t)q->a <= 1) r->result = v->relay(net, q->a != 0);
        break;
    }
}

static void online_dispatch(uint32_t op, LsbBuf *req, LsbBuf *rep) {
    OnlineRequest q;
    lsb_r_bytes(req, &q, sizeof(q));
    if (req->err || !q.user || !q.pipe || q.key_bytes > LSB_KEY_CAP ||
        q.value_bytes > LSB_VALUE_CAP || q.payload_bytes > LSB_PACKET_MAX ||
        q.key_bytes + q.value_bytes + q.payload_bytes != req->cap - req->pos) return;
    const char *key = (const char *)req->buf + req->pos;
    const char *value = key + q.key_bytes;
    const void *payload = value + q.value_bytes;
    if ((q.key_bytes && !online_string(key, q.key_bytes)) ||
        (q.value_bytes && !online_string(value, q.value_bytes))) return;
    if (rep->cap < sizeof(OnlineReply) + LSB_KEY_CAP + LSB_VALUE_CAP) return;
    OnlineReply r = {0};
    uint8_t *out = rep->buf + sizeof(r);
    if (op == LSB_OP_LOBBY) lobby_dispatch(&q, key, value, payload, &r, out);
    else peer_dispatch(&q, payload, &r, out, rep->cap - sizeof(r));
    lsb_w_bytes(rep, &r, sizeof(r));
    rep->pos += r.bytes;
}
