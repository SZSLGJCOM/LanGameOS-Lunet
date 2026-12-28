/* Host fixture for Wine's Source Reader. The included function bodies come from
 * the patched upstream reader.c. Only the COM endpoints below are simulated. */
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

typedef unsigned int UINT, UINT32, DWORD;
typedef unsigned long long UINT64;
typedef long long LONGLONG;
typedef int HRESULT, BOOL, GUID, DXGI_FORMAT, MF_ATTRIBUTE_TYPE;
typedef void *HANDLE;
#define FALSE 0
#define TRUE 1
#define S_OK 0
#define FAILED(hr) ((hr) < 0)
#define SUCCEEDED(hr) ((hr) >= 0)
#define E_UNEXPECTED (-1)
#define MF_E_ATTRIBUTENOTFOUND (-2)
#define MF_E_NO_SAMPLE_TIMESTAMP (-3)
#define MF_E_NO_SAMPLE_DURATION (-4)
#define INVALID_HANDLE_VALUE ((HANDLE)(intptr_t)-1)
#define ARRAY_SIZE(a) (sizeof(a) / sizeof((a)[0]))
#define EQ(key) static const GUID key
EQ(MF_SA_D3D11_SHARED)=0, MF_SA_D3D11_SHARED_WITHOUT_MUTEX=1, MF_SA_D3D11_HW_PROTECTED=2,
    MF_MT_DRM_FLAGS=3, MF_SA_D3D11_USAGE=4, MF_SA_BUFFERS_PER_SAMPLE=5, MF_SA_REQUIRED_SAMPLE_COUNT=6,
    MF_SA_REQUIRED_SAMPLE_COUNT_PROGRESSIVE=7, MF_SA_MINIMUM_OUTPUT_SAMPLE_COUNT=8,
    MF_SA_MINIMUM_OUTPUT_SAMPLE_COUNT_PROGRESSIVE=9, MF_SOURCE_READER_D3D11_BIND_FLAGS=10,
    MF_SA_D3D11_BINDFLAGS=11, MF_MT_FRAME_SIZE=12, MF_MT_SUBTYPE=13;
EQ(IID_IMFDXGIBuffer)=20, IID_ID3D11Texture2D=21, IID_IUnknown=22, IID_IDXGIResource=23, IID_IMFTrackedSample=24,
    IID_IMFDXGIDeviceManager=25, IID_ID3D11Device=26, IID_ID3D10Multithread=27;
EQ(MFVideoFormat_ARGB32)=31, MFVideoFormat_RGB32=32, MFVideoFormat_ABGR32=33;
enum {DXGI_FORMAT_UNKNOWN=0, DXGI_FORMAT_B8G8R8A8_UNORM=87, DXGI_FORMAT_B8G8R8X8_UNORM=88,
    DXGI_FORMAT_R8G8B8A8_UNORM=28, D3D11_USAGE_DEFAULT=0, D3D11_BIND_SHADER_RESOURCE=8,
    D3D11_RESOURCE_MISC_SHARED=2, D3D11_CREATE_DEVICE_SINGLETHREADED=1, SOURCE_READER_DXGI_DEVICE_MANAGER=16};
enum video_delivery { VIDEO_NONE, VIDEO_DIRECT, VIDEO_GPU_COPY, VIDEO_CPU_COPY };
typedef struct { UINT Width, Height, Format, ArraySize, MipLevels, Usage, CPUAccessFlags, MiscFlags, BindFlags;
    struct { UINT Count, Quality; } SampleDesc; } D3D11_TEXTURE2D_DESC;

typedef struct endpoint {
    int attributes[16], tracked, handle, removed, stale, fail_alloc, fail_copy, fail_meta, fail_length, short_copy;
    UINT count, length, subresource, device_flags, format;
    UINT64 size;
    struct endpoint *buffer, *texture, *device;
    D3D11_TEXTURE2D_DESC desc;
} OBJ;
typedef OBJ IMFMediaBuffer, IMFSample, IMFTrackedSample, IMFAttributes, IMFMediaType, IMFDXGIBuffer, IMFDXGIDeviceManager,
    ID3D11Texture2D, ID3D11Device, ID3D11DeviceContext, ID3D11Resource, ID3D10Multithread, IUnknown, IDXGIResource;
struct media_stream { IMFMediaType *current; OBJ *allocator; BOOL allow_surface_copy, allow_surface_reuse;
    enum video_delivery last_delivery; };
struct source_reader { OBJ *device_manager, *attributes; unsigned int flags; };
static OBJ input, output, src_buf, dst_buf, src_tex, dst_tex, device, other, type, options;
static struct source_reader reader;
static struct media_stream stream;
static int allocations, copies, cpu_copies, flushes, released;
enum { ABSENT = -1024, WRONG_TYPE = -1025 };
static HRESULT attribute(OBJ *o, const GUID *key, unsigned int *v)
{
    if (o->attributes[*key] == ABSENT) return MF_E_ATTRIBUTENOTFOUND;
    if (o->attributes[*key] == WRONG_TYPE) return -10;
    *v = o->attributes[*key]; return S_OK;
}
static HRESULT item_type(OBJ *o, const GUID *key, int *v)
{
    *v = 0; return o->attributes[*key] == ABSENT ? MF_E_ATTRIBUTENOTFOUND : S_OK;
}
static HRESULT query(OBJ *o, const GUID *iid, void **p)
{
    *p = NULL;
    if ((*iid == IID_IMFTrackedSample && !o->tracked) || (*iid == IID_IMFDXGIBuffer && !o->texture)) return -11;
    *p = o; return S_OK;
}
static HRESULT alloc(OBJ *pool, OBJ **out)
{
    ++allocations;
    if (pool->fail_alloc) return pool->fail_alloc;
    *out = &output; return S_OK;
}
static HRESULT indexed_buffer(OBJ *sample, unsigned int i, OBJ **out)
{
    if (i >= sample->count) return -12;
    *out = sample->buffer; return S_OK;
}
static HRESULT cpu_copy(OBJ *sample, OBJ *dst)
{
    ++cpu_copies;
    if (sample->fail_copy) return sample->fail_copy;
    dst->length = sample->buffer->length - !!sample->short_copy;
    return S_OK;
}
#define IMFAttributes_GetUINT32 attribute
#define IMFAttributes_GetItemType item_type
#define IsEqualGUID(a,b) (*(a) == *(b))
#define IMFMediaType_GetGUID(o,k,p) (*(p)=(o)->format, S_OK)
#define IMFMediaType_GetUINT64(o,k,p) (*(p)=(o)->size, S_OK)
#define IMFMediaBuffer_QueryInterface query
#define IMFSample_QueryInterface query
#define IUnknown_QueryInterface query
#define ID3D11Texture2D_QueryInterface query
#define ID3D11DeviceContext_QueryInterface query
#define IMFDXGIBuffer_GetSubresourceIndex(o,p) (*(p)=(o)->subresource, S_OK)
#define IMFDXGIBuffer_GetResource(o,i,p) (*(p)=(o)->texture, S_OK)
#define ID3D11Texture2D_GetDesc(o,p) (*(p)=(o)->desc)
#define ID3D11Texture2D_GetDevice(o,p) (*(p)=(o)->device)
#define IDXGIResource_GetSharedHandle(o,p) (*(p)=(HANDLE)(intptr_t)(o)->handle,S_OK)
#define IMFDXGIDeviceManager_OpenDeviceHandle(o,p) (*(p)=(void *)(o), S_OK)
#define IMFDXGIDeviceManager_GetVideoService(o,h,i,p) (*(p)=(o), S_OK)
#define IMFDXGIDeviceManager_TestDevice(o,h) ((o)->stale)
#define ID3D11Device_GetCreationFlags(o) ((o)->device_flags)
#define ID3D11Device_GetImmediateContext(o,p) (*(p)=(o))
#define ID3D11Device_GetDeviceRemovedReason(o) ((o)->removed)
#define IMFVideoSampleAllocatorEx_AllocateSample alloc
#define IMFSample_GetBufferCount(o,p) (*(p)=(o)->count, S_OK)
#define IMFSample_GetTotalLength(o,p) (*(p)=(o)->buffer->length, S_OK)
#define IMFSample_GetBufferByIndex indexed_buffer
#define IMFMediaBuffer_GetCurrentLength(o,p) (*(p)=(o)->length, S_OK)
#define IMFMediaBuffer_SetCurrentLength(o,v) ((o)->fail_length ? (o)->fail_length : ((o)->length=(v),S_OK))
#define IMFSample_GetSampleTime(o,p) (*(p)=5, S_OK)
#define IMFSample_GetSampleDuration(o,p) (*(p)=2, S_OK)
#define IMFSample_GetSampleFlags(o,p) (*(p)=0, S_OK)
#define IMFSample_CopyAllItems(o,p) ((o)->fail_meta)
#define IMFSample_SetSampleTime(o,v) S_OK
#define IMFSample_SetSampleDuration(o,v) S_OK
#define IMFSample_SetSampleFlags(o,v) S_OK
#define IMFSample_CopyToBuffer cpu_copy
#define ID3D10Multithread_Enter(o) ((void)(o))
#define ID3D10Multithread_Leave(o) ((void)(o))
#define ID3D11DeviceContext_Flush(o) (++flushes)
#define ID3D11DeviceContext_CopySubresourceRegion(c,d,i,x,y,z,s,j,b) (++copies)
#define release(o) ((void)(o), ++released)
#define IUnknown_Release release
#define IMFDXGIBuffer_Release release
#define IMFMediaBuffer_Release release
#define IDXGIResource_Release release
#define IMFTrackedSample_Release release
#define ID3D10Multithread_Release release
#define ID3D11DeviceContext_Release release
#define ID3D11Device_Release release
#define ID3D11Texture2D_Release release
#define IMFDXGIDeviceManager_Release release
#define IMFDXGIDeviceManager_CloseDeviceHandle(o,h) ((void)(h))
#define MESSAGE(...) ((void)(names[route]), (void)reason)
#include "reader-delivery.inc"

static void reset(void)
{
    OBJ *objects[] = {&input,&output,&src_buf,&dst_buf,&src_tex,&dst_tex,&device,&other,&type,&options};
    for (size_t i=0; i<ARRAY_SIZE(objects); i++) {
        memset(objects[i],0,sizeof(*objects[i]));
        for (size_t j=0;j<ARRAY_SIZE(objects[i]->attributes);j++) objects[i]->attributes[j]=ABSENT;
    }
    input.count=output.count=1; input.buffer=&src_buf; output.buffer=&dst_buf;
    src_buf.texture=&src_tex; dst_buf.texture=&dst_tex; src_tex.device=dst_tex.device=&device;
    src_tex.desc=(D3D11_TEXTURE2D_DESC){.Width=8,.Height=8,.Format=87,.MipLevels=1,.ArraySize=1,.SampleDesc.Count=1,
        .BindFlags=8,.MiscFlags=2}; dst_tex.desc=src_tex.desc; dst_tex.desc.BindFlags=40; dst_tex.desc.MiscFlags=0;
    src_buf.length=8*8*4; type.format=MFVideoFormat_ARGB32; type.size=((UINT64)8<<32)|8;
    input.tracked=src_tex.handle=TRUE; options.attributes[MF_SOURCE_READER_D3D11_BIND_FLAGS]=8;
    stream=(struct media_stream){.current=&type,.allocator=&output};
    reader=(struct source_reader){.device_manager=&device,.attributes=&options,.flags=SOURCE_READER_DXGI_DEVICE_MANAGER};
    allocations=copies=cpu_copies=flushes=released=0;
}
static int checks;
static void expect(enum video_delivery route, HRESULT hr, BOOL allocation_failed)
{
    IMFSample *result=(void *)1; BOOL retry=99;
    stream.allow_surface_copy=video_surface_policy(&options);
    stream.allow_surface_reuse=stream.allow_surface_copy && video_reader_read_only(&options);
    assert(video_deliver_sample(&reader,&stream,&input,&result,&retry)==hr);
    assert(retry==allocation_failed && stream.last_delivery==route);
    if (route == VIDEO_DIRECT) assert(!result && !allocations && !copies && !cpu_copies && flushes==1);
    if (route == VIDEO_GPU_COPY) assert(result==&output && allocations==1 && copies==1 && !cpu_copies &&
            dst_buf.length==src_buf.length);
    if (route == VIDEO_CPU_COPY) assert(result==&output && allocations==1 && !copies && cpu_copies==1);
    if (allocation_failed) assert(!result);
    ++checks;
}
#define CASE(change,route) do { reset(); change; expect(route,S_OK,FALSE); } while (0)
#define ERROR_CASE(change,hr) do { reset(); change; expect(VIDEO_NONE,hr,FALSE); } while (0)
int main(void)
{
    CASE((void)0,VIDEO_DIRECT);
    CASE(options.attributes[MF_SA_D3D11_SHARED_WITHOUT_MUTEX]=TRUE,VIDEO_DIRECT);
    CASE(src_tex.desc.Format=28;type.format=MFVideoFormat_ABGR32,VIDEO_DIRECT);
    CASE(src_tex.desc.Format=88;type.format=MFVideoFormat_RGB32,VIDEO_DIRECT);
    CASE(src_tex.desc.MiscFlags=0,VIDEO_GPU_COPY);
    CASE(src_tex.handle=0,VIDEO_GPU_COPY);
    CASE(src_tex.handle=-1,VIDEO_GPU_COPY);
    CASE(src_tex.desc.BindFlags|=32,VIDEO_GPU_COPY);
    CASE(options.attributes[MF_SOURCE_READER_D3D11_BIND_FLAGS]=ABSENT,VIDEO_GPU_COPY);
    CASE(options.attributes[MF_SOURCE_READER_D3D11_BIND_FLAGS]=40,VIDEO_GPU_COPY);
    CASE(options.attributes[MF_SA_D3D11_BINDFLAGS]=32,VIDEO_GPU_COPY);
    CASE(type.attributes[MF_SA_D3D11_BINDFLAGS]=40,VIDEO_GPU_COPY);
    CASE(src_tex.desc.MiscFlags=0;dst_tex.device=&other,VIDEO_CPU_COPY);
    CASE(src_tex.desc.MiscFlags=0;dst_tex.desc.Width=16,VIDEO_CPU_COPY);
    CASE(src_tex.desc.BindFlags=40;dst_buf.texture=&src_tex,VIDEO_CPU_COPY);
    CASE(options.attributes[MF_SA_D3D11_SHARED]=TRUE,VIDEO_CPU_COPY);
    CASE(options.attributes[MF_SA_D3D11_SHARED]=FALSE,VIDEO_CPU_COPY);
    CASE(type.attributes[MF_SA_D3D11_SHARED_WITHOUT_MUTEX]=FALSE,VIDEO_CPU_COPY);
    CASE(type.attributes[MF_SA_D3D11_SHARED_WITHOUT_MUTEX]=WRONG_TYPE,VIDEO_CPU_COPY);
    CASE(type.attributes[MF_MT_DRM_FLAGS]=1,VIDEO_CPU_COPY);
    CASE(options.attributes[MF_SA_D3D11_HW_PROTECTED]=1,VIDEO_CPU_COPY);
    CASE(options.attributes[MF_SA_D3D11_USAGE]=2,VIDEO_CPU_COPY);
    CASE(options.attributes[MF_SA_BUFFERS_PER_SAMPLE]=2,VIDEO_CPU_COPY);
    CASE(type.attributes[MF_SA_MINIMUM_OUTPUT_SAMPLE_COUNT]=4,VIDEO_CPU_COPY);
    CASE(input.tracked=FALSE,VIDEO_CPU_COPY);
    CASE(input.count=2,VIDEO_CPU_COPY);
    CASE(src_buf.texture=NULL,VIDEO_CPU_COPY);
    CASE(src_buf.subresource=1,VIDEO_CPU_COPY);
    CASE(src_tex.device=&other,VIDEO_CPU_COPY);
    CASE(src_tex.desc.MiscFlags=0x100,VIDEO_CPU_COPY);
    CASE(src_tex.desc.MiscFlags=0x80000,VIDEO_CPU_COPY);
    CASE(src_tex.desc.MiscFlags=0x800,VIDEO_CPU_COPY);
    CASE(src_tex.desc.Format=28,VIDEO_CPU_COPY);
    CASE(src_tex.desc.Width=7,VIDEO_CPU_COPY);
    CASE(src_tex.desc.ArraySize=2,VIDEO_CPU_COPY);
    CASE(src_tex.desc.MipLevels=2,VIDEO_CPU_COPY);
    CASE(src_tex.desc.SampleDesc.Count=2,VIDEO_CPU_COPY);
    CASE(src_tex.desc.CPUAccessFlags=1,VIDEO_CPU_COPY);
    CASE(src_buf.length--,VIDEO_CPU_COPY);
    CASE(type.format=77,VIDEO_CPU_COPY);
    CASE(device.device_flags=D3D11_CREATE_DEVICE_SINGLETHREADED,VIDEO_CPU_COPY);
    reset(); input.tracked=FALSE; output.fail_alloc=-22; expect(VIDEO_NONE,-22,TRUE);
    ERROR_CASE(device.removed=-23,-23);
    ERROR_CASE(device.stale=-24,-24);
    ERROR_CASE(src_tex.desc.MiscFlags=0;input.fail_meta=-25,-25);
    ERROR_CASE(src_tex.desc.MiscFlags=0;dst_buf.fail_length=-26,-26);
    ERROR_CASE(input.tracked=FALSE;input.fail_copy=-27,-27);
    ERROR_CASE(input.tracked=FALSE;input.short_copy=TRUE,E_UNEXPECTED);
    ERROR_CASE(input.count=0,E_UNEXPECTED);
    printf("Source Reader: %d delivery, fallback and error cases passed\n",checks);
    return 0;
}
