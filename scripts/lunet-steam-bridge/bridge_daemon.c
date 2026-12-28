/*
 * lunet-steam-bridge — Native AArch64 Linux daemon bridging Windows Wine games'
 * steam_api64.dll (via lunet-steamclient64.dll) to the user's own logged-in official
 * ARM64 Steam client (/opt/steam/linuxarm64/steamclient.so).
 *
 * Strictly clean-room:
 *  - Dynamically dlopen()s /opt/steam/linuxarm64/steamclient.so at runtime (never bundled).
 *  - Delegates EVERY auth, ownership, stats, achievement, cloud, and callback call directly
 *    to the user's official Steam client.
 *  - Binds 127.0.0.1:0 with TCP_NODELAY and enforces a 256-bit per-session random token.
 */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <pthread.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <unistd.h>

#include "protocol.h"

/* ---------- AArch64 Linux System V / Itanium C++ ABI Steamworks vtables ---------- */

typedef int32_t HSteamPipe;
typedef int32_t HSteamUser;
typedef uint64_t SteamAPICall_t;

typedef struct {
    HSteamUser m_hSteamUser;
    int32_t m_iCallback;
    uint8_t *m_pubParam;
    int32_t m_cubParam;
} LinuxCallbackMsg_t;

typedef void *(*CreateInterfaceFn)(const char *name, int *rc);
typedef bool (*SteamBGetCallbackFn)(HSteamPipe pipe, LinuxCallbackMsg_t *pMsg);
typedef void (*SteamFreeLastCallbackFn)(HSteamPipe pipe);
typedef bool (*SteamGetAPICallResultFn)(HSteamPipe pipe, SteamAPICall_t hCall,
                                        void *pCallback, int cubCallback,
                                        int iCallbackExpected, bool *pbFailed);
typedef void (*SteamReleaseThreadLocalFn)(bool bThreadExit);

typedef struct {
    HSteamPipe (*CreateSteamPipe)(void *self);                                       /* 0 */
    bool (*BReleaseSteamPipe)(void *self, HSteamPipe pipe);                          /* 1 */
    HSteamUser (*ConnectToGlobalUser)(void *self, HSteamPipe pipe);                  /* 2 */
    HSteamUser (*CreateLocalUser)(void *self, HSteamPipe *pipe, int accountType);    /* 3 */
    void (*ReleaseUser)(void *self, HSteamPipe pipe, HSteamUser user);               /* 4 */
    void *(*GetISteamUser)(void *self, HSteamUser u, HSteamPipe p, const char *v);   /* 5 */
    void *(*GetISteamGameServer)(void *self, HSteamUser u, HSteamPipe p, const char *v); /* 6 */
    void (*SetLocalIPBinding)(void *self, const void *ip, uint16_t port);            /* 7 */
    void *(*GetISteamFriends)(void *self, HSteamUser u, HSteamPipe p, const char *v);/* 8 */
    void *(*GetISteamUtils)(void *self, HSteamPipe p, const char *v);                /* 9 */
    void *(*GetISteamMatchmaking)(void *self, HSteamUser u, HSteamPipe p, const char *v); /* 10 */
    void *(*GetISteamMatchmakingServers)(void *self, HSteamUser u, HSteamPipe p, const char *v); /* 11 */
    void *(*GetISteamGenericInterface)(void *self, HSteamUser u, HSteamPipe p, const char *v); /* 12 */
    void *(*GetISteamUserStats)(void *self, HSteamUser u, HSteamPipe p, const char *v); /* 13 */
    void *(*GetISteamGameServerStats)(void *self, HSteamUser u, HSteamPipe p, const char *v); /* 14 */
    void *(*GetISteamApps)(void *self, HSteamUser u, HSteamPipe p, const char *v);   /* 15 */
    void *(*GetISteamNetworking)(void *self, HSteamUser u, HSteamPipe p, const char *v); /* 16 */
    void *(*GetISteamRemoteStorage)(void *self, HSteamUser u, HSteamPipe p, const char *v); /* 17 */
    void *slot18;
    void *slot19;
    void *slot20;
    uint32_t (*GetIPCCallCount)(void *self);                                         /* 21 */
    void *slot22;
    bool (*BShutdownIfAllPipesClosed)(void *self);                                   /* 23 */
} LinuxISteamClientVtbl;
typedef struct { LinuxISteamClientVtbl *v; } LinuxISteamClient;

/* SteamUser023 on AArch64 Linux */
typedef struct {
    HSteamUser (*GetHSteamUser)(void *self);                                         /* 0 */
    bool (*BLoggedOn)(void *self);                                                   /* 1 */
    uint64_t (*GetSteamID)(void *self);                                              /* 2 */
    void *slot3;
    void *slot4;
    void *slot5;
    bool (*GetUserDataFolder)(void *self, char *buf, int cubBuf);                    /* 6 */
    void *slot7;
    void *slot8;
    void *slot9;
    void *slot10;
    void *slot11;
    void *slot12;
    uint32_t (*GetAuthSessionTicket)(void *self, void *pTicket, int cbMax, uint32_t *pcbTicket, const void *pIdentity); /* 13 */
    void *slot14; /* GetAuthTicketForWebApi in 023 */
    void *slot15;
    void *slot16;
    void (*CancelAuthTicket)(void *self, uint32_t hAuthTicket);                      /* 17 */
    int (*UserHasLicenseForApp)(void *self, uint64_t steamID, uint32_t appID);       /* 18 */
    bool (*BIsBehindNAT)(void *self);                                                /* 19 */
    void *slot20;
    void *slot21;
    void *slot22;
    int (*GetGameBadgeLevel)(void *self, int nSeries, bool bFoil);                   /* 23 */
    int (*GetPlayerSteamLevel)(void *self);                                          /* 24 */
} LinuxISteamUser023Vtbl;
typedef struct { LinuxISteamUser023Vtbl *v; } LinuxISteamUser023;

/* STEAMAPPS_INTERFACE_VERSION008 on AArch64 Linux */
typedef struct {
    bool (*BIsSubscribed)(void *self);                                               /* 0 */
    bool (*BIsLowViolence)(void *self);                                              /* 1 */
    bool (*BIsCybercafe)(void *self);                                                /* 2 */
    bool (*BIsVACBanned)(void *self);                                                /* 3 */
    const char *(*GetCurrentGameLanguage)(void *self);                               /* 4 */
    const char *(*GetAvailableGameLanguages)(void *self);                            /* 5 */
    bool (*BIsSubscribedApp)(void *self, uint32_t appID);                            /* 6 */
    bool (*BIsDlcInstalled)(void *self, uint32_t appID);                             /* 7 */
    uint32_t (*GetEarliestPurchaseUnixTime)(void *self, uint32_t appID);             /* 8 */
    bool (*BIsSubscribedFromFreeWeekend)(void *self);                                /* 9 */
    int (*GetDLCCount)(void *self);                                                  /* 10 */
    bool (*BGetDLCDataByIndex)(void *self, int idx, uint32_t *pAppID, bool *pbAvail, char *pchName, int cchMax); /* 11 */
    void *slot12;
    void *slot13;
    void *slot14;
    bool (*GetCurrentBetaName)(void *self, char *pchName, int cchMax);               /* 15 */
    void *slot16;
    uint32_t (*GetInstalledDepots)(void *self, uint32_t appID, uint32_t *pvecDepots, uint32_t cMaxDepots); /* 17 */
    uint32_t (*GetAppInstallDir)(void *self, uint32_t appID, char *pchFolder, uint32_t cchMax); /* 18 */
    bool (*BIsAppInstalled)(void *self, uint32_t appID);                             /* 19 */
    uint64_t (*GetAppOwner)(void *self);                                             /* 20 */
    const char *(*GetLaunchQueryParam)(void *self, const char *pchKey);              /* 21 */
    bool (*GetDlcDownloadProgress)(void *self, uint32_t appID, uint64_t *punDown, uint64_t *punTotal); /* 22 */
    int (*GetAppBuildId)(void *self);                                                /* 23 */
    void *slot24;
    SteamAPICall_t (*GetFileDetails)(void *self, const char *pszFileName);           /* 25 */
    int (*GetLaunchCommandLine)(void *self, char *pszCommandLine, int cubMax);       /* 26 */
    bool (*BIsSubscribedFromFamilySharing)(void *self);                              /* 27 */
    bool (*BIsTimedTrial)(void *self, uint32_t *punAllowed, uint32_t *punPlayed);    /* 28 */
} LinuxISteamApps008Vtbl;
typedef struct { LinuxISteamApps008Vtbl *v; } LinuxISteamApps008;

/* SteamUtils010 on AArch64 Linux */
typedef struct {
    uint32_t (*GetSecondsSinceAppActive)(void *self);                                /* 0 */
    uint32_t (*GetSecondsSinceComputerActive)(void *self);                           /* 1 */
    int (*GetConnectedUniverse)(void *self);                                         /* 2 */
    uint32_t (*GetServerRealTime)(void *self);                                       /* 3 */
    const char *(*GetIPCountry)(void *self);                                         /* 4 */
    bool (*GetImageSize)(void *self, int iImage, uint32_t *pnWidth, uint32_t *pnHeight); /* 5 */
    bool (*GetImageRGBA)(void *self, int iImage, uint8_t *pubDest, int nDestSize);   /* 6 */
    void *slot7;
    uint8_t (*GetCurrentBatteryPower)(void *self);                                   /* 8 */
    uint32_t (*GetAppID)(void *self);                                                /* 9 */
    void *slot10;
    bool (*IsAPICallCompleted)(void *self, SteamAPICall_t hCall, bool *pbFailed);    /* 11 */
    int (*GetAPICallFailureReason)(void *self, SteamAPICall_t hCall);                /* 12 */
    bool (*GetAPICallResult)(void *self, SteamAPICall_t hCall, void *pCb, int cubCb, int iExp, bool *pbFailed); /* 13 */
    void *slot14;
    uint32_t (*GetIPCCallCount)(void *self);                                         /* 15 */
    void *slot16;
    bool (*IsOverlayEnabled)(void *self);                                            /* 17 */
    void *slot18;
    SteamAPICall_t (*CheckFileSignature)(void *self, const char *szFileName);        /* 19 */
    void *slot20;
    void *slot21;
    void *slot22;
    const char *(*GetSteamUILanguage)(void *self);                                   /* 23 */
    void *slot24;
    void *slot25;
    bool (*IsSteamInBigPictureMode)(void *self);                                     /* 26 */
    void *slot27;
    void *slot28;
    void *slot29;
    void *slot30;
    bool (*InitFilterText)(void *self, uint32_t unFilterOptions);                    /* 31 */
    int (*FilterText)(void *self, int eContext, uint64_t sourceSteamID, const char *pchInput, char *pchOut, uint32_t nOutSize); /* 32 */
    void *slot33;
    bool (*IsSteamRunningOnSteamDeck)(void *self);                                   /* 34 */
} LinuxISteamUtils010Vtbl;
typedef struct { LinuxISteamUtils010Vtbl *v; } LinuxISteamUtils010;

#pragma pack(push, 4)
typedef struct {
    uint64_t m_gameID;
    uint32_t m_unGameIP;
    uint16_t m_usGamePort;
    uint16_t m_usQueryPort;
    uint64_t m_steamIDLobby;
} LinuxFriendGameInfo_t;

typedef struct {
    uint64_t m_steamIDUser;
    int32_t m_nGlobalRank;
    int32_t m_nScore;
    int32_t m_cDetails;
    uint64_t m_hUGC;
} LinuxLeaderboardEntry_t;
#pragma pack(pop)

/* SteamFriends017 on AArch64 Linux (has SetPersonaName at slot 1) */
typedef struct {
    const char *(*GetPersonaName)(void *self);                                       /* 0 */
    void *slot1_SetPersonaName;                                                      /* 1 */
    int (*GetPersonaState)(void *self);                                              /* 2 */
    int (*GetFriendCount)(void *self, int iFriendFlags);                             /* 3 */
    uint64_t (*GetFriendByIndex)(void *self, int iFriend, int iFriendFlags);         /* 4 */
    int (*GetFriendRelationship)(void *self, uint64_t steamIDFriend);                /* 5 */
    int (*GetFriendPersonaState)(void *self, uint64_t steamIDFriend);                /* 6 */
    const char *(*GetFriendPersonaName)(void *self, uint64_t steamIDFriend);         /* 7 */
    bool (*GetFriendGamePlayed)(void *self, uint64_t steamIDFriend, LinuxFriendGameInfo_t *pInfo); /* 8 */
    void *slot9;
    int (*GetFriendSteamLevel)(void *self, uint64_t steamIDFriend);                  /* 10 */
    void *pad11_17[7];                                                               /* 11..17 */
    int (*GetClanCount)(void *self);                                                 /* 18 */
    uint64_t (*GetClanByIndex)(void *self, int iClan);                               /* 19 */
    const char *(*GetClanName)(void *self, uint64_t steamIDClan);                    /* 20 */
    const char *(*GetClanTag)(void *self, uint64_t steamIDClan);                     /* 21 */
    void *pad22_33[12];                                                              /* 22..33 */
    int (*GetSmallFriendAvatar)(void *self, uint64_t steamIDFriend);                 /* 34 */
    int (*GetMediumFriendAvatar)(void *self, uint64_t steamIDFriend);                /* 35 */
    int (*GetLargeFriendAvatar)(void *self, uint64_t steamIDFriend);                 /* 36 */
    bool (*RequestUserInformation)(void *self, uint64_t steamIDUser, bool bRequireNameOnly); /* 37 */
    void *pad38_42[5];                                                               /* 38..42 */
    bool (*SetRichPresence)(void *self, const char *pchKey, const char *pchValue);   /* 43 */
    void (*ClearRichPresence)(void *self);                                           /* 44 */
    const char *(*GetFriendRichPresence)(void *self, uint64_t steamIDFriend, const char *pchKey); /* 45 */
    int (*GetFriendRichPresenceKeyCount)(void *self, uint64_t steamIDFriend);        /* 46 */
    const char *(*GetFriendRichPresenceKeyByIndex)(void *self, uint64_t steamIDFriend, int iKey); /* 47 */
    void (*RequestFriendRichPresence)(void *self, uint64_t steamIDFriend);           /* 48 */
} LinuxISteamFriends017Vtbl;
typedef struct { LinuxISteamFriends017Vtbl *v; } LinuxISteamFriends017;

/* STEAMUSERSTATS_INTERFACE_VERSION012 on AArch64 Linux (Itanium declaration order: int BEFORE float/double!) */
typedef struct {
    bool (*RequestCurrentStats)(void *self);                                         /* 0 */
    bool (*GetStatInt32)(void *self, const char *pchName, int32_t *pData);           /* 1 */
    bool (*GetStatFloat)(void *self, const char *pchName, float *pData);             /* 2 */
    bool (*SetStatInt32)(void *self, const char *pchName, int32_t nData);            /* 3 */
    bool (*SetStatFloat)(void *self, const char *pchName, float fData);              /* 4 */
    bool (*UpdateAvgRateStat)(void *self, const char *pchName, float flCount, double dLen); /* 5 */
    bool (*GetAchievement)(void *self, const char *pchName, bool *pbAchieved);       /* 6 */
    bool (*SetAchievement)(void *self, const char *pchName);                         /* 7 */
    bool (*ClearAchievement)(void *self, const char *pchName);                       /* 8 */
    bool (*GetAchievementAndUnlockTime)(void *self, const char *pchName, bool *pbAch, uint32_t *punTime); /* 9 */
    bool (*StoreStats)(void *self);                                                  /* 10 */
    int (*GetAchievementIcon)(void *self, const char *pchName);                      /* 11 */
    const char *(*GetAchievementDisplayAttribute)(void *self, const char *pchName, const char *pchKey); /* 12 */
    bool (*IndicateAchievementProgress)(void *self, const char *pchName, uint32_t nCur, uint32_t nMax); /* 13 */
    uint32_t (*GetNumAchievements)(void *self);                                      /* 14 */
    const char *(*GetAchievementName)(void *self, uint32_t iAchievement);            /* 15 */
    SteamAPICall_t (*RequestUserStats)(void *self, uint64_t steamIDUser);            /* 16 */
    bool (*GetUserStatInt32)(void *self, uint64_t steamIDUser, const char *pchName, int32_t *pData); /* 17 */
    bool (*GetUserStatFloat)(void *self, uint64_t steamIDUser, const char *pchName, float *pData);   /* 18 */
    bool (*GetUserAchievement)(void *self, uint64_t steamIDUser, const char *pchName, bool *pbAchieved); /* 19 */
    bool (*GetUserAchievementAndUnlockTime)(void *self, uint64_t steamIDUser, const char *pchName, bool *pbAch, uint32_t *punTime); /* 20 */
    bool (*ResetAllStats)(void *self, bool bAchievementsToo);                        /* 21 */
    SteamAPICall_t (*FindOrCreateLeaderboard)(void *self, const char *name, int sort, int disp); /* 22 */
    SteamAPICall_t (*FindLeaderboard)(void *self, const char *name);                 /* 23 */
    const char *(*GetLeaderboardName)(void *self, uint64_t hLeaderboard);            /* 24 */
    int (*GetLeaderboardEntryCount)(void *self, uint64_t hLeaderboard);              /* 25 */
    int (*GetLeaderboardSortMethod)(void *self, uint64_t hLeaderboard);              /* 26 */
    int (*GetLeaderboardDisplayType)(void *self, uint64_t hLeaderboard);             /* 27 */
    SteamAPICall_t (*DownloadLeaderboardEntries)(void *self, uint64_t hLeaderboard, int eReq, int nStart, int nEnd); /* 28 */
    SteamAPICall_t (*DownloadLeaderboardEntriesForUsers)(void *self, uint64_t hLeaderboard, uint64_t *prgUsers, int cUsers); /* 29 */
    bool (*GetDownloadedLeaderboardEntry)(void *self, uint64_t hEntries, int idx, LinuxLeaderboardEntry_t *pEntry, int32_t *pDetails, int cDetailsMax); /* 30 */
    SteamAPICall_t (*UploadLeaderboardScore)(void *self, uint64_t hLeaderboard, int eMethod, int32_t nScore, const int32_t *pDetails, int cDetails); /* 31 */
    SteamAPICall_t (*AttachLeaderboardUGC)(void *self, uint64_t hLeaderboard, uint64_t hUGC); /* 32 */
    SteamAPICall_t (*GetNumberOfCurrentPlayers)(void *self);                         /* 33 */
    SteamAPICall_t (*RequestGlobalAchievementPercentages)(void *self);               /* 34 */
    int (*GetMostAchievedAchievementInfo)(void *self, char *pchName, uint32_t unBufLen, float *pflPct, bool *pbAch); /* 35 */
    int (*GetNextMostAchievedAchievementInfo)(void *self, int iPrev, char *pchName, uint32_t unBufLen, float *pflPct, bool *pbAch); /* 36 */
    bool (*GetAchievementAchievedPercent)(void *self, const char *pchName, float *pflPct); /* 37 */
    SteamAPICall_t (*RequestGlobalStats)(void *self, int nHistoryDays);              /* 38 */
    bool (*GetGlobalStatInt64)(void *self, const char *pchName, int64_t *pData);     /* 39 */
    bool (*GetGlobalStatDouble)(void *self, const char *pchName, double *pData);     /* 40 */
} LinuxISteamUserStats012Vtbl;
typedef struct { LinuxISteamUserStats012Vtbl *v; } LinuxISteamUserStats012;

/* STEAMREMOTESTORAGE_INTERFACE_VERSION016 on AArch64 Linux */
typedef struct {
    bool (*FileWrite)(void *self, const char *pchFile, const void *pvData, int32_t cubData); /* 0 */
    int32_t (*FileRead)(void *self, const char *pchFile, void *pvData, int32_t cubToRead);   /* 1 */
    SteamAPICall_t (*FileWriteAsync)(void *self, const char *pchFile, const void *pvData, uint32_t cubData); /* 2 */
    SteamAPICall_t (*FileReadAsync)(void *self, const char *pchFile, uint32_t nOffset, uint32_t cubToRead);  /* 3 */
    bool (*FileReadAsyncComplete)(void *self, SteamAPICall_t hReadCall, void *pvBuffer, uint32_t cubToRead); /* 4 */
    bool (*FileForget)(void *self, const char *pchFile);                             /* 5 */
    bool (*FileDelete)(void *self, const char *pchFile);                             /* 6 */
    SteamAPICall_t (*FileShare)(void *self, const char *pchFile);                    /* 7 */
    bool (*SetSyncPlatforms)(void *self, const char *pchFile, int ePlatform);        /* 8 */
    uint64_t (*FileWriteStreamOpen)(void *self, const char *pchFile);                /* 9 */
    bool (*FileWriteStreamWriteChunk)(void *self, uint64_t hStream, const void *pvData, int32_t cubData); /* 10 */
    bool (*FileWriteStreamClose)(void *self, uint64_t hStream);                      /* 11 */
    bool (*FileWriteStreamCancel)(void *self, uint64_t hStream);                     /* 12 */
    bool (*FileExists)(void *self, const char *pchFile);                             /* 13 */
    bool (*FilePersisted)(void *self, const char *pchFile);                          /* 14 */
    int32_t (*GetFileSize)(void *self, const char *pchFile);                         /* 15 */
    int64_t (*GetFileTimestamp)(void *self, const char *pchFile);                    /* 16 */
    int (*GetSyncPlatforms)(void *self, const char *pchFile);                        /* 17 */
    int32_t (*GetFileCount)(void *self);                                             /* 18 */
    const char *(*GetFileNameAndSize)(void *self, int iFile, int32_t *pnSize);       /* 19 */
    bool (*GetQuota)(void *self, uint64_t *pnTotal, uint64_t *puAvail);              /* 20 */
    bool (*IsCloudEnabledForAccount)(void *self);                                    /* 21 */
    bool (*IsCloudEnabledForApp)(void *self);                                        /* 22 */
    void (*SetCloudEnabledForApp)(void *self, bool bEnabled);                        /* 23 */
    void *pad24_56[33];                                                              /* 24..56 */
    bool (*BeginFileWriteBatch)(void *self);                                         /* 57 */
    bool (*EndFileWriteBatch)(void *self);                                           /* 58 */
} LinuxISteamRemoteStorage016Vtbl;
typedef struct { LinuxISteamRemoteStorage016Vtbl *v; } LinuxISteamRemoteStorage016;

/* ---------- Global bridge state ---------- */

static pthread_mutex_t g_steam_mu = PTHREAD_MUTEX_INITIALIZER;
static void *g_dl = NULL;
static CreateInterfaceFn g_CreateInterface = NULL;
static SteamBGetCallbackFn g_BGetCallback = NULL;
static SteamFreeLastCallbackFn g_FreeLastCallback = NULL;
static SteamGetAPICallResultFn g_GetAPICallResult = NULL;
static SteamReleaseThreadLocalFn g_ReleaseTLS = NULL;
static LinuxISteamClient *g_client = NULL;

static char g_token[LSB_TOKEN_HEX_LEN + 1];
static volatile sig_atomic_t g_stop = 0;
static int g_listen_fd = -1;
static bool g_trace = false;

static void on_signal(int sig) {
    (void)sig;
    g_stop = 1;
    if (g_listen_fd >= 0) {
        shutdown(g_listen_fd, SHUT_RDWR);
        close(g_listen_fd);
        g_listen_fd = -1;
    }
}

static int gen_random_token(char out[LSB_TOKEN_HEX_LEN + 1]) {
    uint8_t raw[32];
    int fd = open("/dev/urandom", O_RDONLY);
    if (fd < 0) return -1;
    size_t got = 0;
    while (got < sizeof(raw)) {
        ssize_t n = read(fd, raw + got, sizeof(raw) - got);
        if (n <= 0) { close(fd); return -1; }
        got += (size_t)n;
    }
    close(fd);
    static const char hex[] = "0123456789abcdef";
    for (size_t i = 0; i < sizeof(raw); i++) {
        out[i * 2]     = hex[(raw[i] >> 4) & 0xF];
        out[i * 2 + 1] = hex[raw[i] & 0xF];
    }
    out[LSB_TOKEN_HEX_LEN] = '\0';
    return 0;
}

static int send_all(int fd, const void *buf, uint32_t len) {
    const uint8_t *p = (const uint8_t *)buf;
    uint32_t off = 0;
    while (off < len) {
        ssize_t n = send(fd, p + off, len - off, MSG_NOSIGNAL);
        if (n < 0) {
            if (errno == EINTR) continue;
            return -1;
        }
        if (n == 0) return -1;
        off += (uint32_t)n;
    }
    return 0;
}

static int recv_all(int fd, void *buf, uint32_t len) {
    uint8_t *p = (uint8_t *)buf;
    uint32_t off = 0;
    while (off < len) {
        ssize_t n = recv(fd, p + off, len - off, 0);
        if (n < 0) {
            if (errno == EINTR) continue;
            return -1;
        }
        if (n == 0) return -1;
        off += (uint32_t)n;
    }
    return 0;
}

static int send_reply(int fd, uint32_t op, const void *data, uint32_t len) {
    LsbHeader h = { LSB_MAGIC, op, len };
    if (send_all(fd, &h, sizeof(h)) != 0) return -1;
    if (len && send_all(fd, data, len) != 0) return -1;
    return 0;
}

static bool init_steamclient(const char *so_path) {
    if (g_client) return true;
    g_dl = dlopen(so_path, RTLD_NOW | RTLD_LOCAL);
    if (!g_dl) {
        fprintf(stderr, "lunet-steam-bridge: dlopen(%s) failed: %s\n", so_path, dlerror());
        return false;
    }
    g_CreateInterface = (CreateInterfaceFn)dlsym(g_dl, "CreateInterface");
    g_BGetCallback = (SteamBGetCallbackFn)dlsym(g_dl, "Steam_BGetCallback");
    g_FreeLastCallback = (SteamFreeLastCallbackFn)dlsym(g_dl, "Steam_FreeLastCallback");
    g_GetAPICallResult = (SteamGetAPICallResultFn)dlsym(g_dl, "Steam_GetAPICallResult");
    g_ReleaseTLS = (SteamReleaseThreadLocalFn)dlsym(g_dl, "Steam_ReleaseThreadLocalMemory");
    if (!g_CreateInterface) {
        fprintf(stderr, "lunet-steam-bridge: CreateInterface symbol missing in %s\n", so_path);
        return false;
    }
    int rc = 0;
    g_client = (LinuxISteamClient *)g_CreateInterface("SteamClient021", &rc);
    if (!g_client) g_client = (LinuxISteamClient *)g_CreateInterface("SteamClient020", &rc);
    if (!g_client) g_client = (LinuxISteamClient *)g_CreateInterface("SteamClient017", &rc);
    if (!g_client) {
        fprintf(stderr, "lunet-steam-bridge: CreateInterface(SteamClient) failed rc=%d\n", rc);
        return false;
    }
    fprintf(stderr, "lunet-steam-bridge: loaded %s client=%p\n", so_path, (void *)g_client);
    return true;
}

static LinuxISteamUser023 *get_user(HSteamUser u, HSteamPipe p) {
    if (!g_client || !u || !p) return NULL;
    return (LinuxISteamUser023 *)g_client->v->GetISteamUser(g_client, u, p, "SteamUser023");
}

static LinuxISteamApps008 *get_apps(HSteamUser u, HSteamPipe p) {
    if (!g_client || !u || !p) return NULL;
    return (LinuxISteamApps008 *)g_client->v->GetISteamApps(g_client, u, p, "STEAMAPPS_INTERFACE_VERSION008");
}

static LinuxISteamUtils010 *get_utils(HSteamPipe p) {
    if (!g_client || !p) return NULL;
    return (LinuxISteamUtils010 *)g_client->v->GetISteamUtils(g_client, p, "SteamUtils010");
}

static LinuxISteamFriends017 *get_friends(HSteamUser u, HSteamPipe p) {
    if (!g_client || !u || !p) return NULL;
    return (LinuxISteamFriends017 *)g_client->v->GetISteamFriends(g_client, u, p, "SteamFriends017");
}

static LinuxISteamUserStats012 *get_stats(HSteamUser u, HSteamPipe p) {
    if (!g_client || !u || !p) return NULL;
    return (LinuxISteamUserStats012 *)g_client->v->GetISteamUserStats(g_client, u, p, "STEAMUSERSTATS_INTERFACE_VERSION012");
}

static LinuxISteamRemoteStorage016 *get_rs(HSteamUser u, HSteamPipe p) {
    if (!g_client || !u || !p) return NULL;
    return (LinuxISteamRemoteStorage016 *)g_client->v->GetISteamRemoteStorage(g_client, u, p, "STEAMREMOTESTORAGE_INTERFACE_VERSION016");
}

#include "online_daemon.h"

/* Never redirect a cloud write/delete to a truncated filename. */
static bool read_cloud_name(LsbBuf *req, char name[512]) {
    uint32_t n = lsb_r_u32(req);
    if (req->err || !n || n >= 512 || n > req->cap - req->pos) return false;
    lsb_r_bytes(req, name, n);
    name[n] = 0;
    return !memchr(name, 0, n);
}

/* Dispatch a single authenticated request under g_steam_mu. */
static void dispatch_op(uint32_t op, LsbBuf *req, LsbBuf *rep) {
    if (!g_client) {
        lsb_w_u8(rep, 0);
        return;
    }

    switch ((LsbOp)op) {
    case LSB_OP_LOBBY:
    case LSB_OP_P2P:
        online_dispatch(op, req, rep);
        break;
    case LSB_OP_PROBE_STATUS: {
        uint8_t ready = 0;
        uint32_t acct = 0;
        uint64_t sid = 0;
        HSteamPipe p = g_client->v->CreateSteamPipe(g_client);
        if (p) {
            HSteamUser u = g_client->v->ConnectToGlobalUser(g_client, p);
            if (u) {
                LinuxISteamUser023 *su = get_user(u, p);
                if (su && su->v->BLoggedOn(su)) {
                    sid = su->v->GetSteamID(su);
                    acct = (uint32_t)(sid & 0xFFFFFFFFu);
                    if (acct != 0) ready = 1;
                }
                g_client->v->ReleaseUser(g_client, p, u);
            }
            g_client->v->BReleaseSteamPipe(g_client, p);
        }
        lsb_w_u8(rep, ready);
        lsb_w_u32(rep, acct);
        lsb_w_u64(rep, sid);
        break;
    }

    /* ---- ISteamClient ---- */
    case LSB_OP_CREATE_PIPE:
        lsb_w_i32(rep, g_client->v->CreateSteamPipe(g_client));
        break;
    case LSB_OP_RELEASE_PIPE: {
        HSteamPipe p = lsb_r_i32(req);
        lsb_w_u8(rep, g_client->v->BReleaseSteamPipe(g_client, p) ? 1 : 0);
        break;
    }
    case LSB_OP_CONNECT_GLOBAL_USER: {
        HSteamPipe p = lsb_r_i32(req);
        HSteamUser u = g_client->v->ConnectToGlobalUser(g_client, p);
        fprintf(stderr, "lunet-steam-bridge: ConnectToGlobalUser(pipe=%d) -> user=%d\n", p, u);
        lsb_w_i32(rep, u);
        break;
    }
    case LSB_OP_CREATE_LOCAL_USER: {
        int32_t atype = lsb_r_i32(req);
        HSteamPipe p = 0;
        HSteamUser u = g_client->v->CreateLocalUser(g_client, &p, atype);
        lsb_w_i32(rep, p);
        lsb_w_i32(rep, u);
        break;
    }
    case LSB_OP_RELEASE_USER: {
        HSteamPipe p = lsb_r_i32(req);
        HSteamUser u = lsb_r_i32(req);
        g_client->v->ReleaseUser(g_client, p, u);
        lsb_w_u8(rep, 1);
        break;
    }
    case LSB_OP_GET_IPC_CALL_COUNT:
        lsb_w_u32(rep, g_client->v->GetIPCCallCount(g_client));
        break;
    case LSB_OP_SHUTDOWN_IF_ALL_PIPES_CLOSED:
        lsb_w_u8(rep, g_client->v->BShutdownIfAllPipesClosed(g_client) ? 1 : 0);
        break;

    /* ---- Callbacks & Async API calls ---- */
    case LSB_OP_GET_CALLBACK: {
        HSteamPipe p = lsb_r_i32(req);
        LinuxCallbackMsg_t msg;
        memset(&msg, 0, sizeof(msg));
        if (g_BGetCallback && g_BGetCallback(p, &msg)) {
            uint32_t clen = (msg.m_cubParam > 0 && msg.m_pubParam) ? (uint32_t)msg.m_cubParam : 0;
            if (clen > 262144u) clen = 262144u;
            if (g_trace) {
                fprintf(stderr, "lunet-steam-bridge: GetCallback pipe=%d user=%d cb=%d len=%u\n",
                        p, msg.m_hSteamUser, msg.m_iCallback, clen);
            }
            lsb_w_u8(rep, 1);
            lsb_w_i32(rep, msg.m_hSteamUser);
            lsb_w_i32(rep, msg.m_iCallback);
            lsb_w_u32(rep, clen);
            if (clen) lsb_w_bytes(rep, msg.m_pubParam, clen);
            /* Free immediately on Linux side so the Steam IPC ring buffer never stalls;
             * Windows side holds its own copy until Steam_FreeLastCallback. */
            if (g_FreeLastCallback) g_FreeLastCallback(p);
        } else {
            lsb_w_u8(rep, 0);
        }
        break;
    }
    case LSB_OP_FREE_LAST_CALLBACK: {
        /* Already freed right after copying payload in LSB_OP_GET_CALLBACK. */
        lsb_w_u8(rep, 1);
        break;
    }
    case LSB_OP_GET_API_CALL_RESULT: {
        HSteamPipe p = lsb_r_i32(req);
        SteamAPICall_t call = lsb_r_u64(req);
        int32_t exp = lsb_r_i32(req);
        uint32_t win_cub = lsb_r_u32(req);
        if (win_cub > 262144u) win_cub = 262144u;
        /* Translate Windows pack(8) struct size to Linux pack(4) size expected by
         * /opt/steam/linuxarm64/steamclient.so before calling GetAPICallResult. */
        uint32_t lcub = lsb_cb_linux_size(exp, win_cub);
        uint32_t alloc_sz = lcub > win_cub ? lcub : win_cub;
        uint8_t *tmp = alloc_sz ? (uint8_t *)calloc(1, alloc_sz) : NULL;
        bool failed = false;
        bool ok = false;
        uint32_t used_cub = lcub;
        if (g_GetAPICallResult) {
            ok = g_GetAPICallResult(p, call, tmp, (int)lcub, exp, &failed);
            if (!ok && lcub != win_cub) {
                failed = false;
                ok = g_GetAPICallResult(p, call, tmp, (int)win_cub, exp, &failed);
                if (ok) used_cub = win_cub;
            }
        } else {
            LinuxISteamUtils010 *ut = get_utils(p);
            if (ut) {
                ok = ut->v->GetAPICallResult(ut, call, tmp, (int)lcub, exp, &failed);
                if (!ok && lcub != win_cub) {
                    failed = false;
                    ok = ut->v->GetAPICallResult(ut, call, tmp, (int)win_cub, exp, &failed);
                    if (ok) used_cub = win_cub;
                }
            }
        }
        if (g_trace) {
            fprintf(stderr, "lunet-steam-bridge: GetAPICallResult call=%llu cb=%d win=%u linux=%u ok=%d fail=%d\n",
                    (unsigned long long)call, exp, win_cub, lcub, ok ? 1 : 0, failed ? 1 : 0);
        }
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_u8(rep, failed ? 1 : 0);
        lsb_w_u32(rep, ok ? used_cub : 0);
        if (ok && used_cub && tmp) lsb_w_bytes(rep, tmp, used_cub);
        free(tmp);
        break;
    }
    case LSB_OP_IS_API_CALL_COMPLETED: {
        HSteamPipe p = lsb_r_i32(req);
        SteamAPICall_t call = lsb_r_u64(req);
        bool failed = false;
        LinuxISteamUtils010 *ut = get_utils(p);
        bool done = ut ? ut->v->IsAPICallCompleted(ut, call, &failed) : false;
        lsb_w_u8(rep, done ? 1 : 0);
        lsb_w_u8(rep, failed ? 1 : 0);
        break;
    }
    case LSB_OP_GET_API_CALL_FAILURE_REASON: {
        HSteamPipe p = lsb_r_i32(req);
        SteamAPICall_t call = lsb_r_u64(req);
        LinuxISteamUtils010 *ut = get_utils(p);
        lsb_w_i32(rep, ut ? ut->v->GetAPICallFailureReason(ut, call) : 0);
        break;
    }

    /* ---- ISteamUser ---- */
    case LSB_OP_USER_B_LOGGED_ON: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamUser023 *su = get_user(u, p);
        lsb_w_u8(rep, (su && su->v->BLoggedOn(su)) ? 1 : 0);
        break;
    }
    case LSB_OP_USER_GET_STEAM_ID: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamUser023 *su = get_user(u, p);
        lsb_w_u64(rep, su ? su->v->GetSteamID(su) : 0);
        break;
    }
    case LSB_OP_USER_GET_DATA_FOLDER: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamUser023 *su = get_user(u, p);
        char buf[1024]; buf[0] = 0;
        bool ok = su ? su->v->GetUserDataFolder(su, buf, sizeof(buf)) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_str(rep, buf);
        break;
    }
    case LSB_OP_USER_HAS_LICENSE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req); uint32_t app = lsb_r_u32(req);
        LinuxISteamUser023 *su = get_user(u, p);
        lsb_w_i32(rep, su ? su->v->UserHasLicenseForApp(su, sid, app) : 2 /* k_EUserHasLicenseResultNoAuth */);
        break;
    }
    case LSB_OP_USER_GET_STEAM_LEVEL: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamUser023 *su = get_user(u, p);
        lsb_w_i32(rep, su ? su->v->GetPlayerSteamLevel(su) : 0);
        break;
    }
    case LSB_OP_USER_GET_AUTH_TICKET: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint32_t max_cb = lsb_r_u32(req);
        if (max_cb > 4096u) max_cb = 4096u;
        uint8_t tbuf[4096];
        uint32_t out_cb = 0;
        LinuxISteamUser023 *su = get_user(u, p);
        uint32_t h = su ? su->v->GetAuthSessionTicket(su, tbuf, (int)max_cb, &out_cb, NULL) : 0;
        if (out_cb > max_cb) out_cb = max_cb;
        lsb_w_u32(rep, h);
        lsb_w_u32(rep, out_cb);
        if (out_cb) lsb_w_bytes(rep, tbuf, out_cb);
        break;
    }
    case LSB_OP_USER_CANCEL_AUTH_TICKET: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint32_t h = lsb_r_u32(req);
        LinuxISteamUser023 *su = get_user(u, p);
        if (su) su->v->CancelAuthTicket(su, h);
        lsb_w_u8(rep, 1);
        break;
    }
    case LSB_OP_USER_BEHIND_NAT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamUser023 *su = get_user(u, p);
        lsb_w_u8(rep, (su && su->v->BIsBehindNAT(su)) ? 1 : 0);
        break;
    }
    case LSB_OP_USER_GET_GAME_BADGE_LEVEL: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        int32_t series = lsb_r_i32(req); uint8_t foil = lsb_r_u8(req);
        LinuxISteamUser023 *su = get_user(u, p);
        lsb_w_i32(rep, su ? su->v->GetGameBadgeLevel(su, series, foil != 0) : 0);
        break;
    }

    /* ---- ISteamApps ---- */
    case LSB_OP_APPS_B_IS_SUBSCRIBED: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamApps008 *sa = get_apps(u, p);
        lsb_w_u8(rep, (sa && sa->v->BIsSubscribed(sa)) ? 1 : 0);
        break;
    }
    case LSB_OP_APPS_B_IS_LOW_VIOLENCE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamApps008 *sa = get_apps(u, p);
        lsb_w_u8(rep, (sa && sa->v->BIsLowViolence(sa)) ? 1 : 0);
        break;
    }
    case LSB_OP_APPS_B_IS_CYBERCAFE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamApps008 *sa = get_apps(u, p);
        lsb_w_u8(rep, (sa && sa->v->BIsCybercafe(sa)) ? 1 : 0);
        break;
    }
    case LSB_OP_APPS_B_IS_VAC_BANNED: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamApps008 *sa = get_apps(u, p);
        lsb_w_u8(rep, (sa && sa->v->BIsVACBanned(sa)) ? 1 : 0);
        break;
    }
    case LSB_OP_APPS_GET_CURRENT_LANG: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamApps008 *sa = get_apps(u, p);
        const char *s = sa ? sa->v->GetCurrentGameLanguage(sa) : "";
        lsb_w_str(rep, s ? s : "");
        break;
    }
    case LSB_OP_APPS_GET_AVAIL_LANGS: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamApps008 *sa = get_apps(u, p);
        const char *s = sa ? sa->v->GetAvailableGameLanguages(sa) : "";
        lsb_w_str(rep, s ? s : "");
        break;
    }
    case LSB_OP_APPS_B_IS_SUBSCRIBED_APP: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint32_t app = lsb_r_u32(req);
        LinuxISteamApps008 *sa = get_apps(u, p);
        lsb_w_u8(rep, (sa && sa->v->BIsSubscribedApp(sa, app)) ? 1 : 0);
        break;
    }
    case LSB_OP_APPS_B_IS_DLC_INSTALLED: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint32_t app = lsb_r_u32(req);
        LinuxISteamApps008 *sa = get_apps(u, p);
        lsb_w_u8(rep, (sa && sa->v->BIsDlcInstalled(sa, app)) ? 1 : 0);
        break;
    }
    case LSB_OP_APPS_GET_EARLIEST_PURCHASE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint32_t app = lsb_r_u32(req);
        LinuxISteamApps008 *sa = get_apps(u, p);
        lsb_w_u32(rep, sa ? sa->v->GetEarliestPurchaseUnixTime(sa, app) : 0);
        break;
    }
    case LSB_OP_APPS_B_IS_FREE_WEEKEND: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamApps008 *sa = get_apps(u, p);
        lsb_w_u8(rep, (sa && sa->v->BIsSubscribedFromFreeWeekend(sa)) ? 1 : 0);
        break;
    }
    case LSB_OP_APPS_GET_DLC_COUNT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamApps008 *sa = get_apps(u, p);
        lsb_w_i32(rep, sa ? sa->v->GetDLCCount(sa) : 0);
        break;
    }
    case LSB_OP_APPS_B_GET_DLC_BY_INDEX: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        int32_t idx = lsb_r_i32(req);
        uint32_t dlc_id = 0; bool avail = false; char name[512]; name[0] = 0;
        LinuxISteamApps008 *sa = get_apps(u, p);
        bool ok = sa ? sa->v->BGetDLCDataByIndex(sa, idx, &dlc_id, &avail, name, sizeof(name)) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_u32(rep, dlc_id);
        lsb_w_u8(rep, avail ? 1 : 0);
        lsb_w_str(rep, name);
        break;
    }
    case LSB_OP_APPS_GET_CURRENT_BETA: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; name[0] = 0;
        LinuxISteamApps008 *sa = get_apps(u, p);
        bool ok = sa ? sa->v->GetCurrentBetaName(sa, name, sizeof(name)) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_str(rep, name);
        break;
    }
    case LSB_OP_APPS_GET_INSTALL_DIR: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint32_t app = lsb_r_u32(req);
        char buf[1024]; buf[0] = 0;
        LinuxISteamApps008 *sa = get_apps(u, p);
        uint32_t len = sa ? sa->v->GetAppInstallDir(sa, app, buf, sizeof(buf)) : 0;
        lsb_w_u32(rep, len);
        lsb_w_str(rep, buf);
        break;
    }
    case LSB_OP_APPS_B_IS_APP_INSTALLED: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint32_t app = lsb_r_u32(req);
        LinuxISteamApps008 *sa = get_apps(u, p);
        lsb_w_u8(rep, (sa && sa->v->BIsAppInstalled(sa, app)) ? 1 : 0);
        break;
    }
    case LSB_OP_APPS_GET_APP_OWNER: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamApps008 *sa = get_apps(u, p);
        lsb_w_u64(rep, sa ? sa->v->GetAppOwner(sa) : 0);
        break;
    }
    case LSB_OP_APPS_GET_LAUNCH_PARAM: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char key[256]; lsb_r_str(req, key, sizeof(key));
        LinuxISteamApps008 *sa = get_apps(u, p);
        const char *s = sa ? sa->v->GetLaunchQueryParam(sa, key) : "";
        lsb_w_str(rep, s ? s : "");
        break;
    }
    case LSB_OP_APPS_GET_BUILD_ID: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamApps008 *sa = get_apps(u, p);
        lsb_w_i32(rep, sa ? sa->v->GetAppBuildId(sa) : 0);
        break;
    }
    case LSB_OP_APPS_GET_LAUNCH_CMDLINE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char buf[1024]; buf[0] = 0;
        LinuxISteamApps008 *sa = get_apps(u, p);
        int len = sa ? sa->v->GetLaunchCommandLine(sa, buf, sizeof(buf)) : 0;
        lsb_w_i32(rep, len);
        lsb_w_str(rep, buf);
        break;
    }
    case LSB_OP_APPS_B_IS_FAMILY_SHARING: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamApps008 *sa = get_apps(u, p);
        lsb_w_u8(rep, (sa && sa->v->BIsSubscribedFromFamilySharing(sa)) ? 1 : 0);
        break;
    }
    case LSB_OP_APPS_B_IS_TIMED_TRIAL: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint32_t allowed = 0, played = 0;
        LinuxISteamApps008 *sa = get_apps(u, p);
        bool ok = sa ? sa->v->BIsTimedTrial(sa, &allowed, &played) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_u32(rep, allowed);
        lsb_w_u32(rep, played);
        break;
    }

    /* ---- ISteamUtils ---- */
    case LSB_OP_UTILS_GET_APP_ID: {
        HSteamPipe p = lsb_r_i32(req);
        LinuxISteamUtils010 *ut = get_utils(p);
        lsb_w_u32(rep, ut ? ut->v->GetAppID(ut) : 0);
        break;
    }
    case LSB_OP_UTILS_GET_UNIVERSE: {
        HSteamPipe p = lsb_r_i32(req);
        LinuxISteamUtils010 *ut = get_utils(p);
        lsb_w_i32(rep, ut ? ut->v->GetConnectedUniverse(ut) : 0);
        break;
    }
    case LSB_OP_UTILS_GET_SERVER_TIME: {
        HSteamPipe p = lsb_r_i32(req);
        LinuxISteamUtils010 *ut = get_utils(p);
        lsb_w_u32(rep, ut ? ut->v->GetServerRealTime(ut) : 0);
        break;
    }
    case LSB_OP_UTILS_GET_IP_COUNTRY: {
        HSteamPipe p = lsb_r_i32(req);
        LinuxISteamUtils010 *ut = get_utils(p);
        const char *s = ut ? ut->v->GetIPCountry(ut) : "";
        lsb_w_str(rep, s ? s : "");
        break;
    }
    case LSB_OP_UTILS_GET_UI_LANG: {
        HSteamPipe p = lsb_r_i32(req);
        LinuxISteamUtils010 *ut = get_utils(p);
        const char *s = ut ? ut->v->GetSteamUILanguage(ut) : "english";
        lsb_w_str(rep, s ? s : "english");
        break;
    }
    case LSB_OP_UTILS_GET_IMAGE_SIZE: {
        HSteamPipe p = lsb_r_i32(req); int32_t img = lsb_r_i32(req);
        uint32_t w = 0, h = 0;
        LinuxISteamUtils010 *ut = get_utils(p);
        bool ok = ut ? ut->v->GetImageSize(ut, img, &w, &h) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_u32(rep, w);
        lsb_w_u32(rep, h);
        break;
    }
    case LSB_OP_UTILS_GET_IMAGE_RGBA: {
        HSteamPipe p = lsb_r_i32(req); int32_t img = lsb_r_i32(req);
        uint32_t sz = lsb_r_u32(req);
        if (sz > 1048576u) sz = 1048576u;
        uint8_t *tmp = sz ? (uint8_t *)malloc(sz) : NULL;
        LinuxISteamUtils010 *ut = get_utils(p);
        bool ok = (ut && tmp) ? ut->v->GetImageRGBA(ut, img, tmp, (int)sz) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_u32(rep, ok ? sz : 0);
        if (ok && sz) lsb_w_bytes(rep, tmp, sz);
        free(tmp);
        break;
    }
    case LSB_OP_UTILS_GET_BATTERY: {
        HSteamPipe p = lsb_r_i32(req);
        LinuxISteamUtils010 *ut = get_utils(p);
        lsb_w_u8(rep, ut ? ut->v->GetCurrentBatteryPower(ut) : 255);
        break;
    }
    case LSB_OP_UTILS_GET_SECS_APP_ACTIVE: {
        HSteamPipe p = lsb_r_i32(req);
        LinuxISteamUtils010 *ut = get_utils(p);
        lsb_w_u32(rep, ut ? ut->v->GetSecondsSinceAppActive(ut) : 0);
        break;
    }
    case LSB_OP_UTILS_GET_SECS_COMP_ACTIVE: {
        HSteamPipe p = lsb_r_i32(req);
        LinuxISteamUtils010 *ut = get_utils(p);
        lsb_w_u32(rep, ut ? ut->v->GetSecondsSinceComputerActive(ut) : 0);
        break;
    }
    case LSB_OP_UTILS_IS_STEAM_DECK: {
        HSteamPipe p = lsb_r_i32(req);
        LinuxISteamUtils010 *ut = get_utils(p);
        lsb_w_u8(rep, (ut && ut->v->IsSteamRunningOnSteamDeck(ut)) ? 1 : 0);
        break;
    }
    case LSB_OP_UTILS_IS_BIG_PICTURE: {
        HSteamPipe p = lsb_r_i32(req);
        LinuxISteamUtils010 *ut = get_utils(p);
        lsb_w_u8(rep, (ut && ut->v->IsSteamInBigPictureMode(ut)) ? 1 : 0);
        break;
    }

    /* ---- ISteamFriends ---- */
    case LSB_OP_FRIENDS_GET_PERSONA_NAME: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        const char *s = sf ? sf->v->GetPersonaName(sf) : "";
        lsb_w_str(rep, s ? s : "");
        break;
    }
    case LSB_OP_FRIENDS_GET_PERSONA_STATE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        lsb_w_i32(rep, sf ? sf->v->GetPersonaState(sf) : 0);
        break;
    }
    case LSB_OP_FRIENDS_GET_FRIEND_COUNT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        int32_t flags = lsb_r_i32(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        lsb_w_i32(rep, sf ? sf->v->GetFriendCount(sf, flags) : 0);
        break;
    }
    case LSB_OP_FRIENDS_GET_FRIEND_BY_INDEX: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        int32_t idx = lsb_r_i32(req); int32_t flags = lsb_r_i32(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        lsb_w_u64(rep, sf ? sf->v->GetFriendByIndex(sf, idx, flags) : 0);
        break;
    }
    case LSB_OP_FRIENDS_GET_FRIEND_NAME: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        const char *s = sf ? sf->v->GetFriendPersonaName(sf, sid) : "";
        lsb_w_str(rep, s ? s : "");
        break;
    }
    case LSB_OP_FRIENDS_GET_FRIEND_STATE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        lsb_w_i32(rep, sf ? sf->v->GetFriendPersonaState(sf, sid) : 0);
        break;
    }
    case LSB_OP_FRIENDS_GET_FRIEND_REL: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        lsb_w_i32(rep, sf ? sf->v->GetFriendRelationship(sf, sid) : 0);
        break;
    }
    case LSB_OP_FRIENDS_GET_FRIEND_LEVEL: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        lsb_w_i32(rep, sf ? sf->v->GetFriendSteamLevel(sf, sid) : 0);
        break;
    }
    case LSB_OP_FRIENDS_SET_RICH_PRESENCE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char k[256], v[512];
        lsb_r_str(req, k, sizeof(k));
        lsb_r_str(req, v, sizeof(v));
        LinuxISteamFriends017 *sf = get_friends(u, p);
        lsb_w_u8(rep, (sf && sf->v->SetRichPresence(sf, k, v)) ? 1 : 0);
        break;
    }
    case LSB_OP_FRIENDS_CLEAR_RICH_PRESENCE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        if (sf) sf->v->ClearRichPresence(sf);
        lsb_w_u8(rep, 1);
        break;
    }
    case LSB_OP_FRIENDS_GET_AVATAR: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req); uint8_t kind = lsb_r_u8(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        int id = 0;
        if (sf) {
            if (kind == 0) id = sf->v->GetSmallFriendAvatar(sf, sid);
            else if (kind == 1) id = sf->v->GetMediumFriendAvatar(sf, sid);
            else id = sf->v->GetLargeFriendAvatar(sf, sid);
        }
        lsb_w_i32(rep, id);
        break;
    }

    /* ---- ISteamUserStats ---- */
    case LSB_OP_STATS_REQUEST_CURRENT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u8(rep, (st && st->v->RequestCurrentStats(st)) ? 1 : 0);
        break;
    }
    case LSB_OP_STATS_GET_INT32: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        int32_t val = 0;
        LinuxISteamUserStats012 *st = get_stats(u, p);
        bool ok = st ? st->v->GetStatInt32(st, name, &val) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_i32(rep, val);
        break;
    }
    case LSB_OP_STATS_GET_FLOAT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        float val = 0.0f;
        LinuxISteamUserStats012 *st = get_stats(u, p);
        bool ok = st ? st->v->GetStatFloat(st, name, &val) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_f32(rep, val);
        break;
    }
    case LSB_OP_STATS_SET_INT32: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        int32_t val = lsb_r_i32(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u8(rep, (st && st->v->SetStatInt32(st, name, val)) ? 1 : 0);
        break;
    }
    case LSB_OP_STATS_SET_FLOAT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        float val = lsb_r_f32(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u8(rep, (st && st->v->SetStatFloat(st, name, val)) ? 1 : 0);
        break;
    }
    case LSB_OP_STATS_UPDATE_AVG_RATE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        float cnt = lsb_r_f32(req); double len = lsb_r_f64(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u8(rep, (st && st->v->UpdateAvgRateStat(st, name, cnt, len)) ? 1 : 0);
        break;
    }
    case LSB_OP_STATS_GET_ACHIEVEMENT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        bool ach = false;
        LinuxISteamUserStats012 *st = get_stats(u, p);
        bool ok = st ? st->v->GetAchievement(st, name, &ach) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_u8(rep, ach ? 1 : 0);
        break;
    }
    case LSB_OP_STATS_SET_ACHIEVEMENT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u8(rep, (st && st->v->SetAchievement(st, name)) ? 1 : 0);
        break;
    }
    case LSB_OP_STATS_CLEAR_ACHIEVEMENT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u8(rep, (st && st->v->ClearAchievement(st, name)) ? 1 : 0);
        break;
    }
    case LSB_OP_STATS_GET_ACH_AND_TIME: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        bool ach = false; uint32_t ut = 0;
        LinuxISteamUserStats012 *st = get_stats(u, p);
        bool ok = st ? st->v->GetAchievementAndUnlockTime(st, name, &ach, &ut) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_u8(rep, ach ? 1 : 0);
        lsb_w_u32(rep, ut);
        break;
    }
    case LSB_OP_STATS_STORE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u8(rep, (st && st->v->StoreStats(st)) ? 1 : 0);
        break;
    }
    case LSB_OP_STATS_GET_NUM_ACH: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u32(rep, st ? st->v->GetNumAchievements(st) : 0);
        break;
    }
    case LSB_OP_STATS_GET_ACH_NAME: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint32_t idx = lsb_r_u32(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        const char *s = st ? st->v->GetAchievementName(st, idx) : "";
        lsb_w_str(rep, s ? s : "");
        break;
    }
    case LSB_OP_STATS_GET_ACH_DISPLAY_ATTR: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256], key[128];
        lsb_r_str(req, name, sizeof(name));
        lsb_r_str(req, key, sizeof(key));
        LinuxISteamUserStats012 *st = get_stats(u, p);
        const char *s = st ? st->v->GetAchievementDisplayAttribute(st, name, key) : "";
        lsb_w_str(rep, s ? s : "");
        break;
    }
    case LSB_OP_STATS_INDICATE_PROGRESS: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        uint32_t cur = lsb_r_u32(req), mx = lsb_r_u32(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u8(rep, (st && st->v->IndicateAchievementProgress(st, name, cur, mx)) ? 1 : 0);
        break;
    }
    case LSB_OP_STATS_RESET_ALL: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint8_t ach = lsb_r_u8(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u8(rep, (st && st->v->ResetAllStats(st, ach != 0)) ? 1 : 0);
        break;
    }
    case LSB_OP_STATS_GET_NUM_PLAYERS: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u64(rep, st ? st->v->GetNumberOfCurrentPlayers(st) : 0);
        break;
    }
    case LSB_OP_STATS_FIND_LEADERBOARD: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u64(rep, st ? st->v->FindLeaderboard(st, name) : 0);
        break;
    }
    case LSB_OP_STATS_FIND_OR_CREATE_LB: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        int32_t sort = lsb_r_i32(req), disp = lsb_r_i32(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u64(rep, st ? st->v->FindOrCreateLeaderboard(st, name, sort, disp) : 0);
        break;
    }

    /* ---- ISteamRemoteStorage ---- */
    case LSB_OP_RS_FILE_WRITE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[512];
        if (!read_cloud_name(req, name)) break;
        uint32_t len = lsb_r_u32(req);
        bool ok = false;
        if (!req->err && len == req->cap - req->pos) {
            LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
            if (rs) ok = rs->v->FileWrite(rs, name, req->buf + req->pos, (int32_t)len);
            req->pos += len;
        }
        lsb_w_u8(rep, ok ? 1 : 0);
        break;
    }
    case LSB_OP_RS_FILE_READ: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[512];
        if (!read_cloud_name(req, name)) break;
        int32_t max_b = lsb_r_i32(req);
        if (max_b < 0) max_b = 0;
        if ((uint32_t)max_b > 2u * 1024u * 1024u) max_b = 2 * 1024 * 1024;
        uint8_t *tmp = max_b ? (uint8_t *)malloc((size_t)max_b) : NULL;
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        int32_t got = (rs && tmp) ? rs->v->FileRead(rs, name, tmp, max_b) : 0;
        if (got < 0) got = 0;
        if (got > max_b) got = max_b;
        lsb_w_i32(rep, got);
        if (got > 0 && tmp) lsb_w_bytes(rep, tmp, (uint32_t)got);
        free(tmp);
        break;
    }
    case LSB_OP_RS_FILE_EXISTS: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[512];
        if (!read_cloud_name(req, name)) break;
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_u8(rep, (rs && rs->v->FileExists(rs, name)) ? 1 : 0);
        break;
    }
    case LSB_OP_RS_FILE_PERSISTED: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[512];
        if (!read_cloud_name(req, name)) break;
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_u8(rep, (rs && rs->v->FilePersisted(rs, name)) ? 1 : 0);
        break;
    }
    case LSB_OP_RS_FILE_DELETE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[512];
        if (!read_cloud_name(req, name)) break;
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_u8(rep, (rs && rs->v->FileDelete(rs, name)) ? 1 : 0);
        break;
    }
    case LSB_OP_RS_FILE_FORGET: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[512];
        if (!read_cloud_name(req, name)) break;
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_u8(rep, (rs && rs->v->FileForget(rs, name)) ? 1 : 0);
        break;
    }
    case LSB_OP_RS_GET_FILE_SIZE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[512];
        if (!read_cloud_name(req, name)) break;
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_i32(rep, rs ? rs->v->GetFileSize(rs, name) : 0);
        break;
    }
    case LSB_OP_RS_GET_FILE_TIMESTAMP: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[512];
        if (!read_cloud_name(req, name)) break;
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_i64(rep, rs ? rs->v->GetFileTimestamp(rs, name) : 0);
        break;
    }
    case LSB_OP_RS_GET_FILE_COUNT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_i32(rep, rs ? rs->v->GetFileCount(rs) : 0);
        break;
    }
    case LSB_OP_RS_GET_FILE_NAME_AND_SIZE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        int32_t idx = lsb_r_i32(req);
        int32_t sz = 0;
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        const char *s = rs ? rs->v->GetFileNameAndSize(rs, idx, &sz) : "";
        if (s && strnlen(s, 512) >= 512) break;
        lsb_w_i32(rep, sz);
        lsb_w_str(rep, s ? s : "");
        break;
    }
    case LSB_OP_RS_GET_QUOTA: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t tot = 0, avail = 0;
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        bool ok = rs ? rs->v->GetQuota(rs, &tot, &avail) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_u64(rep, tot);
        lsb_w_u64(rep, avail);
        break;
    }
    case LSB_OP_RS_IS_CLOUD_ACCOUNT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_u8(rep, (rs && rs->v->IsCloudEnabledForAccount(rs)) ? 1 : 0);
        break;
    }
    case LSB_OP_RS_IS_CLOUD_APP: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_u8(rep, (rs && rs->v->IsCloudEnabledForApp(rs)) ? 1 : 0);
        break;
    }
    case LSB_OP_RS_SET_CLOUD_APP: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint8_t en = lsb_r_u8(req);
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        if (rs) rs->v->SetCloudEnabledForApp(rs, en != 0);
        lsb_w_u8(rep, 1);
        break;
    }
    case LSB_OP_RS_BEGIN_BATCH: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_u8(rep, (rs && rs->v->BeginFileWriteBatch(rs)) ? 1 : 0);
        break;
    }
    case LSB_OP_RS_END_BATCH: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_u8(rep, (rs && rs->v->EndFileWriteBatch(rs)) ? 1 : 0);
        break;
    }

    /* ---- ISteamApps extended ---- */
    case LSB_OP_APPS_GET_INSTALLED_DEPOTS: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint32_t app = lsb_r_u32(req); uint32_t cmax = lsb_r_u32(req);
        if (cmax > 1024u) cmax = 1024u;
        uint32_t depots[1024];
        LinuxISteamApps008 *sa = get_apps(u, p);
        uint32_t got = (sa && cmax) ? sa->v->GetInstalledDepots(sa, app, depots, cmax) : 0;
        if (got > cmax) got = cmax;
        lsb_w_u32(rep, got);
        for (uint32_t i = 0; i < got; i++) lsb_w_u32(rep, depots[i]);
        break;
    }
    case LSB_OP_APPS_GET_DLC_DOWNLOAD_PROGRESS: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint32_t app = lsb_r_u32(req);
        uint64_t down = 0, tot = 0;
        LinuxISteamApps008 *sa = get_apps(u, p);
        bool ok = sa ? sa->v->GetDlcDownloadProgress(sa, app, &down, &tot) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_u64(rep, down);
        lsb_w_u64(rep, tot);
        break;
    }
    case LSB_OP_APPS_GET_FILE_DETAILS: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[512]; lsb_r_str(req, name, sizeof(name));
        LinuxISteamApps008 *sa = get_apps(u, p);
        lsb_w_u64(rep, sa ? sa->v->GetFileDetails(sa, name) : 0);
        break;
    }

    /* ---- ISteamUtils extended ---- */
    case LSB_OP_UTILS_CHECK_FILE_SIGNATURE: {
        HSteamPipe p = lsb_r_i32(req);
        char name[512]; lsb_r_str(req, name, sizeof(name));
        LinuxISteamUtils010 *ut = get_utils(p);
        lsb_w_u64(rep, ut ? ut->v->CheckFileSignature(ut, name) : 0);
        break;
    }
    case LSB_OP_UTILS_INIT_FILTER_TEXT: {
        HSteamPipe p = lsb_r_i32(req); uint32_t opts = lsb_r_u32(req);
        LinuxISteamUtils010 *ut = get_utils(p);
        lsb_w_u8(rep, (ut && ut->v->InitFilterText(ut, opts)) ? 1 : 0);
        break;
    }
    case LSB_OP_UTILS_FILTER_TEXT: {
        HSteamPipe p = lsb_r_i32(req);
        int32_t ctx = lsb_r_i32(req); uint64_t sid = lsb_r_u64(req);
        char in_msg[2048]; lsb_r_str(req, in_msg, sizeof(in_msg));
        uint32_t out_cap = lsb_r_u32(req);
        if (out_cap > 2048u) out_cap = 2048u;
        char out_msg[2048]; out_msg[0] = 0;
        LinuxISteamUtils010 *ut = get_utils(p);
        int r = (ut && out_cap) ? ut->v->FilterText(ut, ctx, sid, in_msg, out_msg, out_cap) : 0;
        out_msg[sizeof(out_msg) - 1] = 0;
        lsb_w_i32(rep, r);
        lsb_w_str(rep, out_msg);
        break;
    }

    /* ---- ISteamFriends extended ---- */
    case LSB_OP_FRIENDS_GET_FRIEND_GAME_PLAYED: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req);
        LinuxFriendGameInfo_t info; memset(&info, 0, sizeof(info));
        LinuxISteamFriends017 *sf = get_friends(u, p);
        bool ok = sf ? sf->v->GetFriendGamePlayed(sf, sid, &info) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_u64(rep, info.m_gameID);
        lsb_w_u32(rep, info.m_unGameIP);
        lsb_w_u32(rep, ((uint32_t)info.m_usQueryPort << 16) | (uint32_t)info.m_usGamePort);
        lsb_w_u64(rep, info.m_steamIDLobby);
        break;
    }
    case LSB_OP_FRIENDS_GET_CLAN_COUNT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        lsb_w_i32(rep, sf ? sf->v->GetClanCount(sf) : 0);
        break;
    }
    case LSB_OP_FRIENDS_GET_CLAN_BY_INDEX: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        int32_t idx = lsb_r_i32(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        lsb_w_u64(rep, sf ? sf->v->GetClanByIndex(sf, idx) : 0);
        break;
    }
    case LSB_OP_FRIENDS_GET_CLAN_NAME: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        const char *s = sf ? sf->v->GetClanName(sf, sid) : "";
        lsb_w_str(rep, s ? s : "");
        break;
    }
    case LSB_OP_FRIENDS_GET_CLAN_TAG: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        const char *s = sf ? sf->v->GetClanTag(sf, sid) : "";
        lsb_w_str(rep, s ? s : "");
        break;
    }
    case LSB_OP_FRIENDS_REQUEST_USER_INFO: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req); uint8_t name_only = lsb_r_u8(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        lsb_w_u8(rep, (sf && sf->v->RequestUserInformation(sf, sid, name_only != 0)) ? 1 : 0);
        break;
    }
    case LSB_OP_FRIENDS_GET_FRIEND_RICH_PRESENCE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req);
        char key[256]; lsb_r_str(req, key, sizeof(key));
        LinuxISteamFriends017 *sf = get_friends(u, p);
        const char *s = sf ? sf->v->GetFriendRichPresence(sf, sid, key) : "";
        lsb_w_str(rep, s ? s : "");
        break;
    }
    case LSB_OP_FRIENDS_GET_FRIEND_RP_KEY_COUNT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        lsb_w_i32(rep, sf ? sf->v->GetFriendRichPresenceKeyCount(sf, sid) : 0);
        break;
    }
    case LSB_OP_FRIENDS_GET_FRIEND_RP_KEY_BY_INDEX: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req); int32_t idx = lsb_r_i32(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        const char *s = sf ? sf->v->GetFriendRichPresenceKeyByIndex(sf, sid, idx) : "";
        lsb_w_str(rep, s ? s : "");
        break;
    }
    case LSB_OP_FRIENDS_REQUEST_FRIEND_RP: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req);
        LinuxISteamFriends017 *sf = get_friends(u, p);
        if (sf) sf->v->RequestFriendRichPresence(sf, sid);
        lsb_w_u8(rep, 1);
        break;
    }

    /* ---- ISteamUserStats extended ---- */
    case LSB_OP_STATS_GET_ACH_ICON: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_i32(rep, st ? st->v->GetAchievementIcon(st, name) : 0);
        break;
    }
    case LSB_OP_STATS_REQUEST_USER_STATS: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u64(rep, st ? st->v->RequestUserStats(st, sid) : 0);
        break;
    }
    case LSB_OP_STATS_GET_USER_INT32: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        int32_t val = 0;
        LinuxISteamUserStats012 *st = get_stats(u, p);
        bool ok = st ? st->v->GetUserStatInt32(st, sid, name, &val) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_i32(rep, val);
        break;
    }
    case LSB_OP_STATS_GET_USER_FLOAT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        float val = 0.0f;
        LinuxISteamUserStats012 *st = get_stats(u, p);
        bool ok = st ? st->v->GetUserStatFloat(st, sid, name, &val) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_f32(rep, val);
        break;
    }
    case LSB_OP_STATS_GET_USER_ACH: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        bool ach = false;
        LinuxISteamUserStats012 *st = get_stats(u, p);
        bool ok = st ? st->v->GetUserAchievement(st, sid, name, &ach) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_u8(rep, ach ? 1 : 0);
        break;
    }
    case LSB_OP_STATS_GET_USER_ACH_TIME: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t sid = lsb_r_u64(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        bool ach = false; uint32_t ut = 0;
        LinuxISteamUserStats012 *st = get_stats(u, p);
        bool ok = st ? st->v->GetUserAchievementAndUnlockTime(st, sid, name, &ach, &ut) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_u8(rep, ach ? 1 : 0);
        lsb_w_u32(rep, ut);
        break;
    }
    case LSB_OP_STATS_GET_LB_NAME: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t lb = lsb_r_u64(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        const char *s = st ? st->v->GetLeaderboardName(st, lb) : "";
        lsb_w_str(rep, s ? s : "");
        break;
    }
    case LSB_OP_STATS_GET_LB_ENTRY_COUNT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t lb = lsb_r_u64(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_i32(rep, st ? st->v->GetLeaderboardEntryCount(st, lb) : 0);
        break;
    }
    case LSB_OP_STATS_GET_LB_SORT_METHOD: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t lb = lsb_r_u64(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_i32(rep, st ? st->v->GetLeaderboardSortMethod(st, lb) : 0);
        break;
    }
    case LSB_OP_STATS_GET_LB_DISPLAY_TYPE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t lb = lsb_r_u64(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_i32(rep, st ? st->v->GetLeaderboardDisplayType(st, lb) : 0);
        break;
    }
    case LSB_OP_STATS_DOWNLOAD_LB_ENTRIES: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t lb = lsb_r_u64(req);
        int32_t ereq = lsb_r_i32(req), rstart = lsb_r_i32(req), rend = lsb_r_i32(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u64(rep, st ? st->v->DownloadLeaderboardEntries(st, lb, ereq, rstart, rend) : 0);
        break;
    }
    case LSB_OP_STATS_DOWNLOAD_LB_FOR_USERS: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t lb = lsb_r_u64(req);
        uint32_t cnt = lsb_r_u32(req);
        if (cnt > 100u) cnt = 100u;
        uint64_t users[100];
        for (uint32_t i = 0; i < cnt; i++) users[i] = lsb_r_u64(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u64(rep, (st && !req->err) ? st->v->DownloadLeaderboardEntriesForUsers(st, lb, users, (int)cnt) : 0);
        break;
    }
    case LSB_OP_STATS_GET_DOWNLOADED_LB_ENTRY: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t entries = lsb_r_u64(req);
        int32_t idx = lsb_r_i32(req), cmax = lsb_r_i32(req);
        if (cmax < 0) cmax = 0;
        if (cmax > 64) cmax = 64;
        LinuxLeaderboardEntry_t ent; memset(&ent, 0, sizeof(ent));
        int32_t details[64]; memset(details, 0, sizeof(details));
        LinuxISteamUserStats012 *st = get_stats(u, p);
        bool ok = st ? st->v->GetDownloadedLeaderboardEntry(st, entries, idx, &ent, cmax ? details : NULL, cmax) : false;
        int32_t dcnt = (ok && ent.m_cDetails > 0) ? ent.m_cDetails : 0;
        if (dcnt > cmax) dcnt = cmax;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_u64(rep, ent.m_steamIDUser);
        lsb_w_i32(rep, ent.m_nGlobalRank);
        lsb_w_i32(rep, ent.m_nScore);
        lsb_w_i32(rep, ent.m_cDetails);
        lsb_w_u64(rep, ent.m_hUGC);
        lsb_w_i32(rep, dcnt);
        for (int32_t i = 0; i < dcnt; i++) lsb_w_i32(rep, details[i]);
        break;
    }
    case LSB_OP_STATS_UPLOAD_LB_SCORE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t lb = lsb_r_u64(req);
        int32_t method = lsb_r_i32(req), score = lsb_r_i32(req), cdet = lsb_r_i32(req);
        if (cdet < 0) cdet = 0;
        if (cdet > 64) cdet = 64;
        int32_t details[64];
        for (int32_t i = 0; i < cdet; i++) details[i] = lsb_r_i32(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u64(rep, (st && !req->err) ? st->v->UploadLeaderboardScore(st, lb, method, score, cdet ? details : NULL, cdet) : 0);
        break;
    }
    case LSB_OP_STATS_ATTACH_LB_UGC: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t lb = lsb_r_u64(req), ugc = lsb_r_u64(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u64(rep, st ? st->v->AttachLeaderboardUGC(st, lb, ugc) : 0);
        break;
    }
    case LSB_OP_STATS_REQUEST_GLOBAL_ACH_PCT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        SteamAPICall_t c = st ? st->v->RequestGlobalAchievementPercentages(st) : 0;
        if (g_trace) fprintf(stderr, "lunet-steam-bridge: RequestGlobalAchievementPercentages -> call=%llu\n", (unsigned long long)c);
        lsb_w_u64(rep, c);
        break;
    }
    case LSB_OP_STATS_GET_MOST_ACH_INFO: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; name[0] = 0;
        float pct = 0.0f; bool ach = false;
        LinuxISteamUserStats012 *st = get_stats(u, p);
        int iter = st ? st->v->GetMostAchievedAchievementInfo(st, name, sizeof(name), &pct, &ach) : -1;
        lsb_w_i32(rep, iter);
        lsb_w_str(rep, name);
        lsb_w_f32(rep, pct);
        lsb_w_u8(rep, ach ? 1 : 0);
        break;
    }
    case LSB_OP_STATS_GET_NEXT_MOST_ACH_INFO: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        int32_t prev = lsb_r_i32(req);
        char name[256]; name[0] = 0;
        float pct = 0.0f; bool ach = false;
        LinuxISteamUserStats012 *st = get_stats(u, p);
        int iter = st ? st->v->GetNextMostAchievedAchievementInfo(st, prev, name, sizeof(name), &pct, &ach) : -1;
        lsb_w_i32(rep, iter);
        lsb_w_str(rep, name);
        lsb_w_f32(rep, pct);
        lsb_w_u8(rep, ach ? 1 : 0);
        break;
    }
    case LSB_OP_STATS_GET_ACH_PCT: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        float pct = 0.0f;
        LinuxISteamUserStats012 *st = get_stats(u, p);
        bool ok = st ? st->v->GetAchievementAchievedPercent(st, name, &pct) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_f32(rep, pct);
        break;
    }
    case LSB_OP_STATS_REQUEST_GLOBAL_STATS: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        int32_t days = lsb_r_i32(req);
        LinuxISteamUserStats012 *st = get_stats(u, p);
        lsb_w_u64(rep, st ? st->v->RequestGlobalStats(st, days) : 0);
        break;
    }
    case LSB_OP_STATS_GET_GLOBAL_INT64: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        int64_t val = 0;
        LinuxISteamUserStats012 *st = get_stats(u, p);
        bool ok = st ? st->v->GetGlobalStatInt64(st, name, &val) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_i64(rep, val);
        break;
    }
    case LSB_OP_STATS_GET_GLOBAL_DOUBLE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[256]; lsb_r_str(req, name, sizeof(name));
        double val = 0.0;
        LinuxISteamUserStats012 *st = get_stats(u, p);
        bool ok = st ? st->v->GetGlobalStatDouble(st, name, &val) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_f64(rep, val);
        break;
    }

    /* ---- ISteamRemoteStorage extended ---- */
    case LSB_OP_RS_FILE_WRITE_ASYNC: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[512];
        if (!read_cloud_name(req, name)) break;
        uint32_t len = lsb_r_u32(req);
        SteamAPICall_t c = 0;
        if (!req->err && len == req->cap - req->pos) {
            LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
            if (rs) c = rs->v->FileWriteAsync(rs, name, req->buf + req->pos, len);
            req->pos += len;
        }
        lsb_w_u64(rep, c);
        break;
    }
    case LSB_OP_RS_FILE_READ_ASYNC: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[512];
        if (!read_cloud_name(req, name)) break;
        uint32_t off = lsb_r_u32(req), to_read = lsb_r_u32(req);
        if (req->err || to_read > 2u * 1024u * 1024u) break;
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_u64(rep, rs ? rs->v->FileReadAsync(rs, name, off, to_read) : 0);
        break;
    }
    case LSB_OP_RS_FILE_READ_ASYNC_COMPLETE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        SteamAPICall_t call = lsb_r_u64(req);
        uint32_t to_read = lsb_r_u32(req);
        if (req->err || to_read > 2u * 1024u * 1024u) break;
        uint8_t *tmp = to_read ? (uint8_t *)calloc(1, to_read) : NULL;
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        bool ok = (rs && (tmp || to_read == 0)) ? rs->v->FileReadAsyncComplete(rs, call, tmp, to_read) : false;
        lsb_w_u8(rep, ok ? 1 : 0);
        lsb_w_u32(rep, ok ? to_read : 0);
        if (ok && to_read && tmp) lsb_w_bytes(rep, tmp, to_read);
        free(tmp);
        break;
    }
    case LSB_OP_RS_FILE_SHARE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[512];
        if (!read_cloud_name(req, name)) break;
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_u64(rep, rs ? rs->v->FileShare(rs, name) : 0);
        break;
    }
    case LSB_OP_RS_SET_SYNC_PLATFORMS: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[512];
        if (!read_cloud_name(req, name)) break;
        int32_t plat = lsb_r_i32(req);
        if (req->err) break;
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_u8(rep, (rs && rs->v->SetSyncPlatforms(rs, name, plat)) ? 1 : 0);
        break;
    }
    case LSB_OP_RS_WRITE_STREAM_OPEN: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[512];
        if (!read_cloud_name(req, name)) break;
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_u64(rep, rs ? rs->v->FileWriteStreamOpen(rs, name) : 0);
        break;
    }
    case LSB_OP_RS_WRITE_STREAM_CHUNK: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t h = lsb_r_u64(req); uint32_t len = lsb_r_u32(req);
        bool ok = false;
        if (!req->err && len <= req->cap - req->pos) {
            LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
            if (rs) ok = rs->v->FileWriteStreamWriteChunk(rs, h, req->buf + req->pos, (int32_t)len);
            req->pos += len;
        }
        lsb_w_u8(rep, ok ? 1 : 0);
        break;
    }
    case LSB_OP_RS_WRITE_STREAM_CLOSE: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t h = lsb_r_u64(req);
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_u8(rep, (rs && rs->v->FileWriteStreamClose(rs, h)) ? 1 : 0);
        break;
    }
    case LSB_OP_RS_WRITE_STREAM_CANCEL: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        uint64_t h = lsb_r_u64(req);
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_u8(rep, (rs && rs->v->FileWriteStreamCancel(rs, h)) ? 1 : 0);
        break;
    }
    case LSB_OP_RS_GET_SYNC_PLATFORMS: {
        HSteamPipe p = lsb_r_i32(req); HSteamUser u = lsb_r_i32(req);
        char name[512];
        if (!read_cloud_name(req, name)) break;
        LinuxISteamRemoteStorage016 *rs = get_rs(u, p);
        lsb_w_i32(rep, rs ? rs->v->GetSyncPlatforms(rs, name) : 0);
        break;
    }

    default:
        lsb_w_u8(rep, 0);
        break;
    }
}

static void *client_thread(void *arg) {
    int fd = (int)(intptr_t)arg;
    int one = 1;
    setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof(one));

    bool authed = false;
    uint32_t rep_cap = 262144u + 64u;
    uint8_t *rep_buf = (uint8_t *)malloc(rep_cap);
    uint8_t *req_buf = NULL;
    uint32_t req_cap = 0;
    if (!rep_buf) { close(fd); return NULL; }

    while (!g_stop) {
        LsbHeader h;
        if (recv_all(fd, &h, sizeof(h)) != 0) break;
        if (h.magic != LSB_MAGIC || h.payload_len > LSB_MAX_PAYLOAD) break;

        if (h.payload_len > req_cap) {
            uint8_t *nb = (uint8_t *)realloc(req_buf, h.payload_len ? h.payload_len : 1);
            if (!nb) break;
            req_buf = nb;
            req_cap = h.payload_len;
        }
        if (h.payload_len && recv_all(fd, req_buf, h.payload_len) != 0) break;

        if (!authed) {
            uint8_t ok = 0;
            if (h.op == LSB_OP_AUTH && h.payload_len == LSB_TOKEN_HEX_LEN &&
                memcmp(req_buf, g_token, LSB_TOKEN_HEX_LEN) == 0) {
                authed = true;
                ok = 1;
            }
            if (send_reply(fd, h.op, &ok, 1) != 0 || !ok) break;
            continue;
        }

        /* P2P reliable messages can exceed the default 256 KiB callback buffer. */
        uint32_t need_rep = (h.op == LSB_OP_RS_FILE_READ || h.op == LSB_OP_RS_FILE_READ_ASYNC_COMPLETE)
            ? (2u * 1024u * 1024u + 64u) : (262144u + 64u);
        if (h.op == LSB_OP_P2P && h.payload_len >= sizeof(OnlineRequest)) {
            OnlineRequest q;
            memcpy(&q, req_buf, sizeof(q));
            if (q.method == NET_READ && q.a > 0 && (uint32_t)q.a <= LSB_PACKET_MAX &&
                (uint32_t)q.a + sizeof(OnlineReply) > need_rep)
                need_rep = (uint32_t)q.a + sizeof(OnlineReply);
        }
        if (need_rep > rep_cap) {
            uint8_t *nb = (uint8_t *)realloc(rep_buf, need_rep);
            if (!nb) break;
            rep_buf = nb;
            rep_cap = need_rep;
        }

        LsbBuf rb, wb;
        lsb_r_init(&rb, req_buf, h.payload_len);
        lsb_w_init(&wb, rep_buf, rep_cap);

        pthread_mutex_lock(&g_steam_mu);
        dispatch_op(h.op, &rb, &wb);
        pthread_mutex_unlock(&g_steam_mu);

        if (send_reply(fd, h.op, rep_buf, wb.err ? 0 : wb.pos) != 0) break;
    }

    free(req_buf);
    free(rep_buf);
    close(fd);
    return NULL;
}

int main(int argc, char **argv) {
    const char *env_file = NULL;
    const char *so_path = "/opt/steam/linuxarm64/steamclient.so";
    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--env-file") == 0 && i + 1 < argc) {
            env_file = argv[++i];
        } else if (strcmp(argv[i], "--steamclient") == 0 && i + 1 < argc) {
            so_path = argv[++i];
        }
    }

    signal(SIGPIPE, SIG_IGN);
    signal(SIGINT, on_signal);
    signal(SIGTERM, on_signal);
    const char *tr = getenv("LUNET_STEAM_BRIDGE_TRACE");
    g_trace = (tr && tr[0] == '1');

    if (gen_random_token(g_token) != 0) {
        fprintf(stderr, "lunet-steam-bridge: failed to generate session token\n");
        return 1;
    }

    if (!init_steamclient(so_path)) {
        return 2;
    }

    int lfd = socket(AF_INET, SOCK_STREAM, 0);
    if (lfd < 0) {
        perror("lunet-steam-bridge: socket");
        return 3;
    }
    int one = 1;
    setsockopt(lfd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof(one));

    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = 0;

    if (bind(lfd, (struct sockaddr *)&addr, sizeof(addr)) != 0 || listen(lfd, 16) != 0) {
        perror("lunet-steam-bridge: bind/listen");
        close(lfd);
        return 4;
    }

    socklen_t alen = sizeof(addr);
    if (getsockname(lfd, (struct sockaddr *)&addr, &alen) != 0) {
        perror("lunet-steam-bridge: getsockname");
        close(lfd);
        return 5;
    }
    uint16_t port = ntohs(addr.sin_port);
    g_listen_fd = lfd;

    if (env_file) {
        char tmp_path[1024];
        snprintf(tmp_path, sizeof(tmp_path), "%s.tmp", env_file);
        int efd = open(tmp_path, O_WRONLY | O_CREAT | O_TRUNC, 0600);
        if (efd >= 0) {
            char body[256];
            int n = snprintf(body, sizeof(body),
                             "LUNET_STEAM_BRIDGE_PORT=%u\nLUNET_STEAM_BRIDGE_TOKEN=%s\n",
                             (unsigned)port, g_token);
            if (n > 0) {
                ssize_t wr = write(efd, body, (size_t)n);
                (void)wr;
            }
            close(efd);
            rename(tmp_path, env_file);
        }
    }

    fprintf(stderr, "lunet-steam-bridge: listening on 127.0.0.1:%u\n", (unsigned)port);
    fflush(stderr);

    while (!g_stop) {
        int cfd = accept(lfd, NULL, NULL);
        if (cfd < 0) {
            if (errno == EINTR) continue;
            break;
        }
        pthread_t th;
        pthread_attr_t attr;
        pthread_attr_init(&attr);
        pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
        if (pthread_create(&th, &attr, client_thread, (void *)(intptr_t)cfd) != 0) {
            close(cfd);
        }
        pthread_attr_destroy(&attr);
    }

    if (g_listen_fd >= 0) close(g_listen_fd);
    if (env_file) unlink(env_file);
    return 0;
}
