/* A controlled IMFMediaType with a palette and codec payload. The Wine
 * conversion routines allocate, initialize and return both descriptors. */
#include <assert.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef int32_t HRESULT, INT32;
typedef uint32_t UINT32, MFPaletteEntry;
typedef uint8_t UINT8;
typedef struct { UINT32 Data1; } GUID;
typedef struct { UINT32 palette, payload; } IMFMediaType;
typedef struct {
    uint16_t wFormatTag, nChannels;
    UINT32 nSamplesPerSec, nAvgBytesPerSec;
    uint16_t nBlockAlign, wBitsPerSample, cbSize;
} WAVEFORMATEX;
typedef struct {
    WAVEFORMATEX Format;
    union { uint16_t wValidBitsPerSample, wSamplesPerBlock; } Samples;
    UINT32 dwChannelMask;
    GUID SubFormat;
} WAVEFORMATEXTENSIBLE;
typedef struct {
    UINT32 dwSize;
    struct {
        UINT32 SourceChromaSubsampling, InterlaceMode, TransferFunction, ColorPrimaries;
        UINT32 TransferMatrix, SourceLighting, NominalRange, VideoFlags;
        UINT32 GeometricAperture, MinimumDisplayAperture, PanScanAperture;
    } videoInfo;
    GUID guidFormat;
    struct { UINT32 AvgBitrate, AvgBitErrorRate, MaxKeyFrameSpacing; } compressedInfo;
    struct { UINT32 Format, PaletteEntries; MFPaletteEntry Palette[]; } surfaceInfo;
} MFVIDEOFORMAT;

static const GUID MFAudioFormat_Base = {0}, MFMediaType_Audio = {1};
static const int MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_MT_USER_DATA, MF_MT_PALETTE;
static const int MF_MT_GEOMETRIC_APERTURE, MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_PAN_SCAN_APERTURE;
static const unsigned int default_channel_mask[] = {0, 1, 3};
#define WINAPI
#define S_OK 0
#define E_INVALIDARG (-1)
#define E_OUTOFMEMORY (-2)
#define SUCCEEDED(hr) ((hr) >= 0)
#define FAILED(hr) ((hr) < 0)
#define TRACE(...) ((void)0)
#define ARRAY_SIZE(a) (sizeof(a) / sizeof((a)[0]))
#define CONTAINING_RECORD(p,t,m) ((t *)((char *)(p) - offsetof(t, m)))
#define WAVE_FORMAT_EXTENSIBLE 0xfffe
#define MFWaveFormatExConvertFlag_ForceExtensible 1
#define IsEqualGUID(a,b) ((a)->Data1 == (b)->Data1)
#define IMFMediaType_GetItem(...) (-1)
#define media_type_get_uint32(...) 0
#define media_type_get_ratio(...) ((void)0)
#define MFVideoFlag_PAD_TO_Mask 0
#define MFVideoFlag_SrcContentHintMask 0
#define MFVideoFlag_AnalogProtected 1
#define MFVideoFlag_DigitallyProtected 2
#define MFVideoFlag_PanScanEnabled 4
#define MFVideoFlag_BottomUpLinearRep 8

static HRESULT IMFMediaType_GetGUID(IMFMediaType *type, const int *key, GUID *guid)
{
    guid->Data1 = key == &MF_MT_MAJOR_TYPE ? 1 : 17;
    return S_OK;
}

static HRESULT IMFMediaType_GetBlobSize(IMFMediaType *type, const int *key, UINT32 *size)
{
    if (key == &MF_MT_PALETTE) *size = type->palette;
    else if (key == &MF_MT_USER_DATA) *size = type->payload;
    else return E_INVALIDARG;
    return *size ? S_OK : E_INVALIDARG;
}

static HRESULT IMFMediaType_GetBlob(IMFMediaType *type, const int *key, void *out, UINT32 size, void *used)
{
    UINT32 bytes;
    if (FAILED(IMFMediaType_GetBlobSize(type, key, &bytes))) return E_INVALIDARG;
    assert(size == bytes);
    memset(out, key == &MF_MT_PALETTE ? 0x17 : 0x32, bytes);
    return S_OK;
}

static UINT32 allocated;
static void *CoTaskMemAlloc(UINT32 bytes)
{
    assert(bytes < 4096);
    allocated = bytes;
    return memset(malloc(bytes), 0xcd, bytes);
}

#include "media.inc"

int main(void)
{
    IMFMediaType type = {8, 7};
    WAVEFORMATEX *audio;
    MFVIDEOFORMAT *video;
    UINT32 bytes;

    for (int with_count = 0; with_count <= 1; ++with_count)
    {
        UINT32 *result = with_count ? &bytes : NULL;
        for (int ext = 0; ext <= 1; ++ext)
        {
            size_t header = ext ? sizeof(WAVEFORMATEXTENSIBLE) : sizeof(WAVEFORMATEX);
            assert(MFCreateWaveFormatExFromMFMediaType(&type, &audio, result, ext) == S_OK);
            assert(allocated == header + type.payload && (!result || bytes == allocated));
            assert(audio->wFormatTag == (ext ? WAVE_FORMAT_EXTENSIBLE : 17));
            assert(audio->cbSize == allocated - sizeof(*audio));
            assert(!memcmp((char *)audio + header, "2222222", type.payload));
            free(audio);
        }
        assert(MFCreateMFVideoFormatFromMFMediaType(&type, &video, result) == S_OK);
        assert(video->dwSize == allocated && (!result || bytes == allocated));
        assert(video->surfaceInfo.PaletteEntries == 2 && video->surfaceInfo.Format == 17);
        assert(video->surfaceInfo.Palette[1] == 0x17171717 && video->surfaceInfo.Palette[2] == 0);
        assert(!memcmp((char *)video + allocated - type.payload, "2222222", type.payload));
        free(video);
    }

    type.palette = type.payload = 0;
    assert(MFCreateMFVideoFormatFromMFMediaType(&type, &video, NULL) == S_OK);
    assert(video->dwSize == sizeof(*video) && !video->surfaceInfo.PaletteEntries);
    free(video);

    allocated = 0;
    type.palette = UINT32_MAX - sizeof(MFVIDEOFORMAT);
    assert(MFCreateMFVideoFormatFromMFMediaType(&type, &video, NULL) == E_INVALIDARG);
    type.palette = 8;
    type.payload = UINT32_MAX;
    assert(MFCreateMFVideoFormatFromMFMediaType(&type, &video, &bytes) == E_INVALIDARG);
    assert(MFCreateWaveFormatExFromMFMediaType(&type, &audio, NULL, 1) == E_INVALIDARG);
    assert(!allocated);
    return 0;
}
