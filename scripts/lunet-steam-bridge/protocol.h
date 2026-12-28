/*
 * Clean-room RPC wire protocol between lunet-steamclient64.dll (Windows x64 under Wine)
 * and lunet-steam-bridge (native AArch64 Linux daemon loading the user's own official
 * /opt/steam/linuxarm64/steamclient.so).
 *
 * Strictly delegates every auth/ownership/stats/cloud operation to the user's running
 * official Steam client. Zero DRM bypasses, zero Valve proprietary binaries shipped.
 */
#ifndef LUNET_STEAM_BRIDGE_PROTOCOL_H
#define LUNET_STEAM_BRIDGE_PROTOCOL_H

#include <stdint.h>

#define LSB_MAGIC 0x4C534231u /* "LSB1" */
#define LSB_MAX_PAYLOAD (4u * 1024u * 1024u)
#define LSB_TOKEN_HEX_LEN 64

typedef struct __attribute__((packed)) {
    uint32_t magic;
    uint32_t op;
    uint32_t payload_len;
} LsbHeader;

typedef enum {
    LSB_OP_AUTH = 1,
    LSB_OP_PROBE_STATUS = 2,

    /* ISteamClient lifecycle */
    LSB_OP_CREATE_PIPE = 10,
    LSB_OP_RELEASE_PIPE = 11,
    LSB_OP_CONNECT_GLOBAL_USER = 12,
    LSB_OP_CREATE_LOCAL_USER = 13,
    LSB_OP_RELEASE_USER = 14,
    LSB_OP_GET_IPC_CALL_COUNT = 15,
    LSB_OP_SHUTDOWN_IF_ALL_PIPES_CLOSED = 16,

    /* Callbacks & async API calls */
    LSB_OP_GET_CALLBACK = 20,
    LSB_OP_FREE_LAST_CALLBACK = 21,
    LSB_OP_GET_API_CALL_RESULT = 22,
    LSB_OP_IS_API_CALL_COMPLETED = 23,
    LSB_OP_GET_API_CALL_FAILURE_REASON = 24,

    /* ISteamUser */
    LSB_OP_USER_B_LOGGED_ON = 30,
    LSB_OP_USER_GET_STEAM_ID = 31,
    LSB_OP_USER_GET_DATA_FOLDER = 32,
    LSB_OP_USER_HAS_LICENSE = 33,
    LSB_OP_USER_GET_STEAM_LEVEL = 34,
    LSB_OP_USER_GET_AUTH_TICKET = 35,
    LSB_OP_USER_CANCEL_AUTH_TICKET = 36,
    LSB_OP_USER_BEHIND_NAT = 37,
    LSB_OP_USER_GET_GAME_BADGE_LEVEL = 38,

    /* ISteamApps */
    LSB_OP_APPS_B_IS_SUBSCRIBED = 50,
    LSB_OP_APPS_B_IS_LOW_VIOLENCE = 51,
    LSB_OP_APPS_B_IS_CYBERCAFE = 52,
    LSB_OP_APPS_B_IS_VAC_BANNED = 53,
    LSB_OP_APPS_GET_CURRENT_LANG = 54,
    LSB_OP_APPS_GET_AVAIL_LANGS = 55,
    LSB_OP_APPS_B_IS_SUBSCRIBED_APP = 56,
    LSB_OP_APPS_B_IS_DLC_INSTALLED = 57,
    LSB_OP_APPS_GET_EARLIEST_PURCHASE = 58,
    LSB_OP_APPS_B_IS_FREE_WEEKEND = 59,
    LSB_OP_APPS_GET_DLC_COUNT = 60,
    LSB_OP_APPS_B_GET_DLC_BY_INDEX = 61,
    LSB_OP_APPS_GET_CURRENT_BETA = 62,
    LSB_OP_APPS_GET_INSTALL_DIR = 63,
    LSB_OP_APPS_B_IS_APP_INSTALLED = 64,
    LSB_OP_APPS_GET_APP_OWNER = 65,
    LSB_OP_APPS_GET_LAUNCH_PARAM = 66,
    LSB_OP_APPS_GET_BUILD_ID = 67,
    LSB_OP_APPS_GET_LAUNCH_CMDLINE = 68,
    LSB_OP_APPS_B_IS_FAMILY_SHARING = 69,
    LSB_OP_APPS_B_IS_TIMED_TRIAL = 70,
    LSB_OP_APPS_GET_INSTALLED_DEPOTS = 71,
    LSB_OP_APPS_GET_DLC_DOWNLOAD_PROGRESS = 72,
    LSB_OP_APPS_GET_FILE_DETAILS = 73,

    /* ISteamUtils */
    LSB_OP_UTILS_GET_APP_ID = 80,
    LSB_OP_UTILS_GET_UNIVERSE = 81,
    LSB_OP_UTILS_GET_SERVER_TIME = 82,
    LSB_OP_UTILS_GET_IP_COUNTRY = 83,
    LSB_OP_UTILS_GET_UI_LANG = 84,
    LSB_OP_UTILS_GET_IMAGE_SIZE = 85,
    LSB_OP_UTILS_GET_IMAGE_RGBA = 86,
    LSB_OP_UTILS_GET_BATTERY = 87,
    LSB_OP_UTILS_GET_SECS_APP_ACTIVE = 88,
    LSB_OP_UTILS_GET_SECS_COMP_ACTIVE = 89,
    LSB_OP_UTILS_IS_STEAM_DECK = 90,
    LSB_OP_UTILS_IS_BIG_PICTURE = 91,
    LSB_OP_UTILS_CHECK_FILE_SIGNATURE = 92,
    LSB_OP_UTILS_INIT_FILTER_TEXT = 93,
    LSB_OP_UTILS_FILTER_TEXT = 94,

    /* ISteamFriends */
    LSB_OP_FRIENDS_GET_PERSONA_NAME = 100,
    LSB_OP_FRIENDS_GET_PERSONA_STATE = 101,
    LSB_OP_FRIENDS_GET_FRIEND_COUNT = 102,
    LSB_OP_FRIENDS_GET_FRIEND_BY_INDEX = 103,
    LSB_OP_FRIENDS_GET_FRIEND_NAME = 104,
    LSB_OP_FRIENDS_GET_FRIEND_STATE = 105,
    LSB_OP_FRIENDS_GET_FRIEND_REL = 106,
    LSB_OP_FRIENDS_GET_FRIEND_LEVEL = 107,
    LSB_OP_FRIENDS_SET_RICH_PRESENCE = 108,
    LSB_OP_FRIENDS_CLEAR_RICH_PRESENCE = 109,
    LSB_OP_FRIENDS_GET_AVATAR = 110,

    /* ISteamUserStats */
    LSB_OP_STATS_REQUEST_CURRENT = 120,
    LSB_OP_STATS_GET_INT32 = 121,
    LSB_OP_STATS_GET_FLOAT = 122,
    LSB_OP_STATS_SET_INT32 = 123,
    LSB_OP_STATS_SET_FLOAT = 124,
    LSB_OP_STATS_UPDATE_AVG_RATE = 125,
    LSB_OP_STATS_GET_ACHIEVEMENT = 126,
    LSB_OP_STATS_SET_ACHIEVEMENT = 127,
    LSB_OP_STATS_CLEAR_ACHIEVEMENT = 128,
    LSB_OP_STATS_GET_ACH_AND_TIME = 129,
    LSB_OP_STATS_STORE = 130,
    LSB_OP_STATS_GET_NUM_ACH = 131,
    LSB_OP_STATS_GET_ACH_NAME = 132,
    LSB_OP_STATS_GET_ACH_DISPLAY_ATTR = 133,
    LSB_OP_STATS_INDICATE_PROGRESS = 134,
    LSB_OP_STATS_RESET_ALL = 135,
    LSB_OP_STATS_GET_NUM_PLAYERS = 136,
    LSB_OP_STATS_FIND_LEADERBOARD = 137,
    LSB_OP_STATS_FIND_OR_CREATE_LB = 138,

    /* ISteamRemoteStorage */
    LSB_OP_RS_FILE_WRITE = 150,
    LSB_OP_RS_FILE_READ = 151,
    LSB_OP_RS_FILE_EXISTS = 152,
    LSB_OP_RS_FILE_PERSISTED = 153,
    LSB_OP_RS_FILE_DELETE = 154,
    LSB_OP_RS_FILE_FORGET = 155,
    LSB_OP_RS_GET_FILE_SIZE = 156,
    LSB_OP_RS_GET_FILE_TIMESTAMP = 157,
    LSB_OP_RS_GET_FILE_COUNT = 158,
    LSB_OP_RS_GET_FILE_NAME_AND_SIZE = 159,
    LSB_OP_RS_GET_QUOTA = 160,
    LSB_OP_RS_IS_CLOUD_ACCOUNT = 161,
    LSB_OP_RS_IS_CLOUD_APP = 162,
    LSB_OP_RS_SET_CLOUD_APP = 163,
    LSB_OP_RS_BEGIN_BATCH = 164,
    LSB_OP_RS_END_BATCH = 165,

    /* ISteamFriends extended */
    LSB_OP_FRIENDS_GET_FRIEND_GAME_PLAYED = 170,
    LSB_OP_FRIENDS_GET_CLAN_COUNT = 171,
    LSB_OP_FRIENDS_GET_CLAN_BY_INDEX = 172,
    LSB_OP_FRIENDS_GET_CLAN_NAME = 173,
    LSB_OP_FRIENDS_GET_CLAN_TAG = 174,
    LSB_OP_FRIENDS_REQUEST_USER_INFO = 175,
    LSB_OP_FRIENDS_GET_FRIEND_RICH_PRESENCE = 176,
    LSB_OP_FRIENDS_GET_FRIEND_RP_KEY_COUNT = 177,
    LSB_OP_FRIENDS_GET_FRIEND_RP_KEY_BY_INDEX = 178,
    LSB_OP_FRIENDS_REQUEST_FRIEND_RP = 179,

    /* ISteamUserStats extended */
    LSB_OP_STATS_GET_ACH_ICON = 190,
    LSB_OP_STATS_REQUEST_USER_STATS = 191,
    LSB_OP_STATS_GET_USER_INT32 = 192,
    LSB_OP_STATS_GET_USER_FLOAT = 193,
    LSB_OP_STATS_GET_USER_ACH = 194,
    LSB_OP_STATS_GET_USER_ACH_TIME = 195,
    LSB_OP_STATS_GET_LB_NAME = 196,
    LSB_OP_STATS_GET_LB_ENTRY_COUNT = 197,
    LSB_OP_STATS_GET_LB_SORT_METHOD = 198,
    LSB_OP_STATS_GET_LB_DISPLAY_TYPE = 199,
    LSB_OP_STATS_DOWNLOAD_LB_ENTRIES = 200,
    LSB_OP_STATS_DOWNLOAD_LB_FOR_USERS = 201,
    LSB_OP_STATS_GET_DOWNLOADED_LB_ENTRY = 202,
    LSB_OP_STATS_UPLOAD_LB_SCORE = 203,
    LSB_OP_STATS_ATTACH_LB_UGC = 204,
    LSB_OP_STATS_REQUEST_GLOBAL_ACH_PCT = 205,
    LSB_OP_STATS_GET_MOST_ACH_INFO = 206,
    LSB_OP_STATS_GET_NEXT_MOST_ACH_INFO = 207,
    LSB_OP_STATS_GET_ACH_PCT = 208,
    LSB_OP_STATS_REQUEST_GLOBAL_STATS = 209,
    LSB_OP_STATS_GET_GLOBAL_INT64 = 210,
    LSB_OP_STATS_GET_GLOBAL_DOUBLE = 211,

    /* ISteamRemoteStorage extended */
    LSB_OP_RS_FILE_WRITE_ASYNC = 220,
    LSB_OP_RS_FILE_READ_ASYNC = 221,
    LSB_OP_RS_FILE_READ_ASYNC_COMPLETE = 222,
    LSB_OP_RS_FILE_SHARE = 223,
    LSB_OP_RS_SET_SYNC_PLATFORMS = 224,
    LSB_OP_RS_WRITE_STREAM_OPEN = 225,
    LSB_OP_RS_WRITE_STREAM_CHUNK = 226,
    LSB_OP_RS_WRITE_STREAM_CLOSE = 227,
    LSB_OP_RS_WRITE_STREAM_CANCEL = 228,
    LSB_OP_RS_GET_SYNC_PLATFORMS = 229,

    LSB_OP_LOBBY = 230,
    LSB_OP_P2P = 231
} LsbOp;

/* Cross-ABI callback struct sizes: Linux ARM64 steamclient.so uses #pragma pack(4),
 * whereas Windows x64 steam_api64.dll / Steamworks.NET uses #pragma pack(8). */
static inline uint32_t lsb_cb_linux_size(int32_t iCallback, uint32_t win_cub) {
    switch (iCallback) {
    case 331:  return 12u;  /* PersonaStateChange_t */
    case 336:  return 12u;  /* FriendRichPresenceUpdate_t */
    case 504:  return 20u;  /* LobbyEnter_t */
    case 505:  return 20u;  /* LobbyDataUpdate_t */
    case 506:  return 28u;  /* LobbyChatUpdate_t */
    case 512:  return 20u;  /* LobbyKicked_t */
    case 513:  return 12u;  /* LobbyCreated_t */
    case 1023: return 36u;  /* FileDetailsResult_t */
    case 1101: return 20u;  /* UserStatsReceived_t */
    case 1102: return 12u;  /* UserStatsStored_t */
    case 1103: return 148u; /* UserAchievementStored_t */
    case 1104: return 12u;  /* LeaderboardFindResult_t */
    case 1105: return 20u;  /* LeaderboardScoresDownloaded_t */
    case 1106: return 28u;  /* LeaderboardScoreUploaded_t */
    case 1110: return 12u;  /* GlobalAchievementPercentagesReady_t */
    case 1111: return 12u;  /* LeaderboardUGCSet_t */
    case 1112: return 12u;  /* GlobalStatsReceived_t */
    case 1203: return 12u;  /* P2PSessionConnectFail_t */
    case 1307: return 272u; /* RemoteStorageFileShareResult_t */
    case 1332: return 20u;  /* RemoteStorageFileReadAsyncComplete_t */
    default:   return win_cub;
    }
}

static inline uint32_t lsb_cb_win_size(int32_t iCallback, uint32_t linux_cub) {
    switch (iCallback) {
    case 331:  return 16u;
    case 336:  return 16u;
    case 504:  return 24u;
    case 505:  return 24u;
    case 506:  return 32u;
    case 512:  return 24u;
    case 513:  return 16u;
    case 1023: return 40u;
    case 1101: return 24u;
    case 1102: return 16u;
    case 1103: return 152u;
    case 1104: return 16u;
    case 1105: return 24u;
    case 1106: return 32u;
    case 1110: return 16u;
    case 1111: return 16u;
    case 1112: return 16u;
    case 1203: return 16u;
    case 1307: return 280u;
    case 1332: return 24u;
    default:   return linux_cub;
    }
}

/* Simple little-endian cursor helpers shared by daemon and Win64 DLL */
typedef struct {
    uint8_t *buf;
    uint32_t cap;
    uint32_t pos;
    int err;
} LsbBuf;

static inline void lsb_w_init(LsbBuf *b, uint8_t *buf, uint32_t cap) {
    b->buf = buf; b->cap = cap; b->pos = 0; b->err = 0;
}
static inline void lsb_r_init(LsbBuf *b, uint8_t *buf, uint32_t len) {
    b->buf = buf; b->cap = len; b->pos = 0; b->err = 0;
}
static inline void lsb_w_bytes(LsbBuf *b, const void *src, uint32_t n) {
    if (b->err || n > b->cap - b->pos) { b->err = 1; return; }
    if (n) {
        const uint8_t *s = (const uint8_t *)src;
        for (uint32_t i = 0; i < n; i++) b->buf[b->pos + i] = s[i];
        b->pos += n;
    }
}
static inline void lsb_r_bytes(LsbBuf *b, void *dst, uint32_t n) {
    if (b->err || n > b->cap - b->pos) { b->err = 1; return; }
    if (n) {
        uint8_t *d = (uint8_t *)dst;
        for (uint32_t i = 0; i < n; i++) d[i] = b->buf[b->pos + i];
        b->pos += n;
    }
}
static inline void lsb_w_u8(LsbBuf *b, uint8_t v)   { lsb_w_bytes(b, &v, 1); }
static inline void lsb_w_i32(LsbBuf *b, int32_t v)  { lsb_w_bytes(b, &v, 4); }
static inline void lsb_w_u32(LsbBuf *b, uint32_t v) { lsb_w_bytes(b, &v, 4); }
static inline void lsb_w_i64(LsbBuf *b, int64_t v)  { lsb_w_bytes(b, &v, 8); }
static inline void lsb_w_u64(LsbBuf *b, uint64_t v) { lsb_w_bytes(b, &v, 8); }
static inline void lsb_w_f32(LsbBuf *b, float v)    { lsb_w_bytes(b, &v, 4); }
static inline void lsb_w_f64(LsbBuf *b, double v)   { lsb_w_bytes(b, &v, 8); }

static inline uint8_t lsb_r_u8(LsbBuf *b)   { uint8_t v = 0; lsb_r_bytes(b, &v, 1); return v; }
static inline int32_t lsb_r_i32(LsbBuf *b)  { int32_t v = 0; lsb_r_bytes(b, &v, 4); return v; }
static inline uint32_t lsb_r_u32(LsbBuf *b) { uint32_t v = 0; lsb_r_bytes(b, &v, 4); return v; }
static inline int64_t lsb_r_i64(LsbBuf *b)  { int64_t v = 0; lsb_r_bytes(b, &v, 8); return v; }
static inline uint64_t lsb_r_u64(LsbBuf *b) { uint64_t v = 0; lsb_r_bytes(b, &v, 8); return v; }
static inline float lsb_r_f32(LsbBuf *b)    { float v = 0; lsb_r_bytes(b, &v, 4); return v; }
static inline double lsb_r_f64(LsbBuf *b)   { double v = 0; lsb_r_bytes(b, &v, 8); return v; }

static inline void lsb_w_str(LsbBuf *b, const char *s) {
    if (!s) { lsb_w_u32(b, 0); return; }
    uint32_t len = 0;
    while (s[len] && len < 65535u) len++;
    lsb_w_u32(b, len);
    lsb_w_bytes(b, s, len);
}

static inline uint32_t lsb_r_str(LsbBuf *b, char *out, uint32_t out_cap) {
    uint32_t len = lsb_r_u32(b);
    if (b->err) { if (out_cap) out[0] = 0; return 0; }
    if (len > b->cap - b->pos) { b->err = 1; if (out_cap) out[0] = 0; return 0; }
    uint32_t copy = (out_cap > 0) ? (len < out_cap - 1 ? len : out_cap - 1) : 0;
    if (copy) lsb_r_bytes(b, out, copy);
    if (len > copy) b->pos += (len - copy);
    if (out_cap) out[copy] = '\0';
    return copy;
}

#endif /* LUNET_STEAM_BRIDGE_PROTOCOL_H */
