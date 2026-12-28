/* Shared little-endian x64 <-> AArch64 wire contract. No native pointers cross the socket.
 * Steamworks ABI references (method order, types and callback layouts):
 * https://github.com/ValveSoftware/source-sdk-2013/tree/master/src/public/steam
 * https://partner.steamgames.com/doc/api/ISteamMatchmaking
 * https://partner.steamgames.com/doc/api/ISteamNetworking
 * https://github.com/ValveSoftware/Proton/blob/bleeding-edge/lsteamclient/steamworks_sdk_143/isteamnetworking.h */
#ifndef LUNET_STEAM_ONLINE_H
#define LUNET_STEAM_ONLINE_H

#define LSB_MM_INTERFACE "SteamMatchMaking009"
#define LSB_NET_INTERFACE "SteamNetworking006"
#define LSB_KEY_CAP 256u
#define LSB_VALUE_CAP 8193u
#define LSB_CHAT_MAX 4096u
#define LSB_PACKET_MAX (1024u * 1024u)

/* The method numbers are the slots of the named versions. Never use them as
 * unchecked function pointers. Both dispatchers handle only explicitly known calls. */
enum LobbyMethod {
    MM_LIST = 4, MM_FILTER_TEXT, MM_FILTER_NUMBER, MM_FILTER_NEAR, MM_FILTER_SLOTS,
    MM_FILTER_DISTANCE, MM_FILTER_COUNT, MM_FILTER_MEMBERS, MM_AT, MM_CREATE, MM_JOIN,
    MM_LEAVE, MM_INVITE, MM_MEMBER_COUNT, MM_MEMBER_AT, MM_GET_DATA, MM_SET_DATA,
    MM_DATA_COUNT, MM_DATA_AT, MM_DELETE_DATA, MM_GET_MEMBER_DATA, MM_SET_MEMBER_DATA,
    MM_SEND_CHAT, MM_READ_CHAT, MM_REFRESH, MM_SET_SERVER, MM_GET_SERVER, MM_SET_LIMIT,
    MM_GET_LIMIT, MM_SET_TYPE, MM_JOINABLE, MM_OWNER, MM_SET_OWNER, MM_LINK
};
enum PeerMethod {
    NET_SEND, NET_AVAILABLE, NET_READ, NET_ACCEPT, NET_CLOSE, NET_CLOSE_CHANNEL,
    NET_STATE, NET_RELAY
};

/* key, value (including terminators if present), then opaque bytes.
 * a/b carry each API's integer arguments in prototype order. */
typedef struct {
    uint64_t id, peer;
    int32_t pipe, user, a, b;
    uint32_t method, key_bytes, value_bytes, payload_bytes;
} OnlineRequest;

/* result is the API return, including full 64-bit async call handles. Data follows
 * the header. peer/detail hold the sender/chat type or game server ID/IP. */
typedef struct {
    uint64_t result, peer;
    uint32_t detail, bytes;
} OnlineReply;

typedef struct {
    uint8_t active, connecting, error, relay;
    int32_t queued_bytes, queued_packets;
    uint32_t ip;
    uint16_t port;
} PeerState;

_Static_assert(sizeof(OnlineRequest) == 48, "online request layout");
_Static_assert(sizeof(OnlineReply) == 24, "online reply layout");
_Static_assert(sizeof(PeerState) == 20, "P2PSessionState_t layout");

static inline bool online_string(const void *data, uint32_t n) {
    const uint8_t *p = data;
    return n && p[n - 1] == 0 && !memchr(p, 0, n - 1);
}
#endif
