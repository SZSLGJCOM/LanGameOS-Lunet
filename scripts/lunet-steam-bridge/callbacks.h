/* ---------- Repack Linux pack(4) callback payloads -> Windows pack(8) ---------- */

static uint32_t repack_callback_payload(int32_t iCallback, const uint8_t *src, uint32_t slen,
                                        uint8_t *dst, uint32_t dcap) {
    if (dcap < 64) return 0;
    if (iCallback == 703 && slen >= 16) {
        /* SteamAPICallCompleted_t: [u64 m_hAsyncCall@0, i32 m_iCallback@8, u32 m_cubParam@12].
         * Rewrite m_cubParam from Linux pack(4) size to Windows pack(8) size so Steamworks.NET
         * and native CallResult dispatchers accept the completion payload size. */
        int32_t inner_cb = 0;
        uint32_t linux_cub = 0;
        memcpy(dst, src, 16);
        memcpy(&inner_cb, src + 8, 4);
        memcpy(&linux_cub, src + 12, 4);
        uint32_t win_cub = lsb_cb_win_size(inner_cb, linux_cub);
        memcpy(dst + 12, &win_cub, 4);
        return 16;
    }
    if (iCallback == 504 || iCallback == 505 || iCallback == 506 || iCallback == 512 ||
        iCallback == 513 || iCallback == 1203) {
        uint32_t expected = lsb_cb_linux_size(iCallback, slen);
        uint32_t win_size = lsb_cb_win_size(iCallback, slen);
        if (slen == win_size) { /* Some Steam clients already use pack(8). */
            memcpy(dst, src, slen);
        } else if (slen == expected) {
            memset(dst, 0, win_size);
            if (iCallback == 513) { /* EResult followed by a naturally aligned uint64 lobby ID */
                memcpy(dst, src, 4);
                memcpy(dst + 8, src + 4, 8);
            } else {
                memcpy(dst, src, slen);
            }
        } else return 0;
        return win_size;
    }
    if ((iCallback == 331 || iCallback == 336 || iCallback == 1102 || iCallback == 1110 || iCallback == 1112) && slen >= 12) {
        /* [u64@0, i32/u32@8]: Linux(12) -> Win(16) */
        memset(dst, 0, 16);
        memcpy(dst, src, 12);
        return 16;
    }
    if (iCallback == 1023 && slen >= 36) {
        /* FileDetailsResult_t: Linux(36) [i32@0, u64@4, u8[20]@12, u32@32]
         *                   -> Win(40)   [i32@0, pad@4, u64@8, u8[20]@16, u32@36] */
        memset(dst, 0, 40);
        memcpy(dst + 0, src + 0, 4);
        memcpy(dst + 8, src + 4, 8);
        memcpy(dst + 16, src + 12, 20);
        memcpy(dst + 36, src + 32, 4);
        return 40;
    }
    if (iCallback == 1101 && slen >= 20) {
        /* UserStatsReceived_t: Linux(20) [u64@0, i32@8, u64@12] -> Win(24) [u64@0, i32@8, pad@12, u64@16] */
        memset(dst, 0, 24);
        memcpy(dst + 0, src + 0, 8);
        memcpy(dst + 8, src + 8, 4);
        memcpy(dst + 16, src + 12, 8);
        return 24;
    }
    if (iCallback == 1103 && slen >= 148 && dcap >= 152) {
        /* UserAchievementStored_t: Linux(148) -> Win(152) (identical member offsets, +4B tail pad) */
        memset(dst, 0, 152);
        memcpy(dst, src, 148);
        return 152;
    }
    if (iCallback == 1104 && slen >= 9) {
        /* LeaderboardFindResult_t: Linux(12) [u64@0, u8@8] -> Win(16) */
        memset(dst, 0, 16);
        memcpy(dst + 0, src + 0, slen < 16 ? slen : 16);
        return 16;
    }
    if ((iCallback == 1105 || iCallback == 1332) && slen >= 20) {
        /* LeaderboardScoresDownloaded_t / RemoteStorageFileReadAsyncComplete_t: Linux(20) -> Win(24) */
        memset(dst, 0, 24);
        memcpy(dst + 0, src + 0, 20);
        return 24;
    }
    if (iCallback == 1106 && slen >= 28) {
        /* LeaderboardScoreUploaded_t: Linux [u8@0, u64@4, i32@12, u8@16, i32@20, i32@24]
         *                          -> Win   [u8@0, u64@8, i32@16, u8@20, i32@24, i32@28] */
        memset(dst, 0, 32);
        dst[0] = src[0];
        memcpy(dst + 8, src + 4, 8);
        memcpy(dst + 16, src + 12, 4);
        dst[20] = src[16];
        memcpy(dst + 24, src + 20, 8);
        return 32;
    }
    if (iCallback == 1111 && slen >= 12) {
        /* LeaderboardUGCSet_t: Linux(12) [i32@0, u64@4] -> Win(16) [i32@0, pad@4, u64@8] */
        memset(dst, 0, 16);
        memcpy(dst + 0, src + 0, 4);
        memcpy(dst + 8, src + 4, 8);
        return 16;
    }
    if (iCallback == 1307 && slen >= 272 && dcap >= 280) {
        /* RemoteStorageFileShareResult_t: Linux(272) [i32@0, u64@4, char[260]@12]
         *                              -> Win(280)   [i32@0, pad@4, u64@8, char[260]@16, pad@276] */
        memset(dst, 0, 280);
        memcpy(dst + 0, src + 0, 4);
        memcpy(dst + 8, src + 4, 8);
        memcpy(dst + 16, src + 12, 260);
        return 280;
    }
    uint32_t n = slen < dcap - 8 ? slen : dcap - 8;
    if (n) memcpy(dst, src, n);
    memset(dst + n, 0, 8);
    return n;
}
