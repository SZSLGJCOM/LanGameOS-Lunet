/* Run only in a disposable test prefix. Exercise PE, MF and XInput, plus
 * a two-colour GDI surface when the compositor is available. */
#define COBJMACROS
#include <windows.h>
#include <xinput.h>
#include <mfapi.h>
#include <mfidl.h>
#include <stdio.h>

#if defined(LUNET_WINDOW)
# define ARCH "window"
int exercise_window(void);
#elif defined(__aarch64__)
# define ARCH "arm64"
#elif defined(__x86_64__)
# define ARCH "x64"
#else
# define ARCH "x86"
#endif

#define REQUIRE(cond) do { if (!(cond)) { \
    fprintf(stderr, "prefix %s failed at %d (%lu)\n", ARCH, __LINE__, GetLastError()); \
    return __LINE__; \
} } while (0)

int main(void)
{
    IMFMediaType *audio = NULL;
    WAVEFORMATEX *format = NULL;
    XINPUT_STATE state;
    DWORD i, result, written;
    char guard[8] = {0};
    HANDLE output;
    const char text[] = "LUNET_TEST_OK " ARCH "\n";
    HMODULE d3d11, d3d12, dxgi, xinput;
    DWORD (WINAPI *read_state)(DWORD, XINPUT_STATE *);

    REQUIRE(GetEnvironmentVariableA("LUNET_ISOLATED_PROBE", guard, sizeof(guard)) == 1 && guard[0] == '1');
    HMODULE ntdll = GetModuleHandleA("ntdll.dll");
    REQUIRE(ntdll && GetProcAddress(ntdll, "wine_get_version"));
#ifdef __aarch64__
    /* The mobile tool ships x86 WoW64 modules, but no ARM32 system DLLs. */
    BOOLEAN supported;
    LONG (WINAPI *guest_machine)(USHORT, BOOLEAN *) =
        (void *)GetProcAddress(ntdll, "RtlWow64IsWowGuestMachineSupported");
    REQUIRE(guest_machine);
    REQUIRE(guest_machine(IMAGE_FILE_MACHINE_I386, &supported) == 0 && supported);
    REQUIRE(guest_machine(IMAGE_FILE_MACHINE_ARMNT, &supported) == 0 && !supported);
#endif
    REQUIRE(SUCCEEDED(CoInitializeEx(NULL, COINIT_MULTITHREADED)));
    REQUIRE(SUCCEEDED(MFStartup(MF_VERSION, MFSTARTUP_LITE)));
    REQUIRE(SUCCEEDED(MFCreateMediaType(&audio)));
    REQUIRE(SUCCEEDED(IMFMediaType_SetGUID(audio, &MF_MT_MAJOR_TYPE, &MFMediaType_Audio)));
    REQUIRE(SUCCEEDED(IMFMediaType_SetGUID(audio, &MF_MT_SUBTYPE, &MFAudioFormat_PCM)));
    REQUIRE(SUCCEEDED(IMFMediaType_SetUINT32(audio, &MF_MT_AUDIO_NUM_CHANNELS, 2)));
    REQUIRE(SUCCEEDED(IMFMediaType_SetUINT32(audio, &MF_MT_AUDIO_BITS_PER_SAMPLE, 16)));
    REQUIRE(SUCCEEDED(IMFMediaType_SetUINT32(audio, &MF_MT_AUDIO_SAMPLES_PER_SECOND, 48000)));
    REQUIRE(SUCCEEDED(IMFMediaType_SetUINT32(audio, &MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)));
    REQUIRE(SUCCEEDED(IMFMediaType_SetUINT32(audio, &MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 192000)));
    REQUIRE(SUCCEEDED(MFCreateWaveFormatExFromMFMediaType(audio, &format, NULL, 0)));
    REQUIRE(format && format->nSamplesPerSec == 48000 && format->nChannels == 2);
    CoTaskMemFree(format);
    IMFMediaType_Release(audio);
    REQUIRE(SUCCEEDED(MFShutdown()));
    CoUninitialize();

    xinput = LoadLibraryA("xinput1_3.dll");
    REQUIRE(xinput != NULL);
    read_state = (void *)GetProcAddress(xinput, "XInputGetState");
    REQUIRE(read_state != NULL);
    result = read_state(0, &state);
    REQUIRE(result == ERROR_SUCCESS || result == ERROR_DEVICE_NOT_CONNECTED);
    for (i = 0; i < 4096; ++i) SwitchToThread();
    dxgi = LoadLibraryA("dxgi.dll");
    REQUIRE(dxgi && GetProcAddress(dxgi, "CreateDXGIFactory1"));
    d3d11 = LoadLibraryA("d3d11.dll");
    REQUIRE(d3d11 && GetProcAddress(d3d11, "D3D11CreateDevice"));
    d3d12 = LoadLibraryA("d3d12.dll");
    REQUIRE(d3d12 && GetProcAddress(d3d12, "D3D12CreateDevice"));
#ifdef LUNET_WINDOW
    REQUIRE(exercise_window());
#endif
    output = CreateFileA("C:\\lunet-probe-" ARCH ".ok", GENERIC_WRITE, 0, NULL, CREATE_NEW, 0, NULL);
    REQUIRE(output != INVALID_HANDLE_VALUE);
    REQUIRE(WriteFile(output, text, sizeof(text)-1, &written, NULL) && written == sizeof(text)-1);
    CloseHandle(output);
    fputs(text, stdout);
    return 0;
}
