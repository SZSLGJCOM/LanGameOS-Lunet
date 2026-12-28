/* Windowed extension of check-prefix.c. A matching readback by Lunet's
 * wl_smoke verifies the guest's actual Wayland buffer, not just exit status. */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>

static int painted;

static LRESULT CALLBACK test_proc(HWND hwnd, UINT msg, WPARAM wparam, LPARAM lparam)
{
    if (msg == WM_PAINT)
    {
        PAINTSTRUCT ps;
        RECT left = {0, 0, 160, 200}, right = {160, 0, 320, 200};
        HBRUSH brush = (HBRUSH)GetStockObject(DC_BRUSH);
        HDC dc = BeginPaint(hwnd, &ps);
        if (!dc) return 0;
        SetDCBrushColor(dc, RGB(17, 83, 149));
        int first = FillRect(dc, &left, brush);
        SetDCBrushColor(dc, RGB(239, 177, 53));
        painted = first && FillRect(dc, &right, brush);
        EndPaint(hwnd, &ps);
        return 0;
    }
    return DefWindowProcW(hwnd, msg, wparam, lparam);
}

int exercise_window(void)
{
    WNDCLASSW cls = {.lpfnWndProc = test_proc, .hInstance = GetModuleHandleW(NULL),
                     .lpszClassName = L"LunetOfflineTest"};
    HWND window;
    MSG msg;
    ULONGLONG end;
    if (!RegisterClassW(&cls)) return 0;
    window = CreateWindowW(cls.lpszClassName, L"Lunet", WS_POPUP | WS_VISIBLE,
                           0, 0, 320, 200, NULL, NULL, cls.hInstance, NULL);
    if (!window) return 0;
    UpdateWindow(window);
    end = GetTickCount64() + 800;
    while (GetTickCount64() < end)
    {
        while (PeekMessageW(&msg, NULL, 0, 0, PM_REMOVE))
            DispatchMessageW(&msg);
        MsgWaitForMultipleObjects(0, NULL, FALSE, 16, QS_ALLINPUT);
    }
    DestroyWindow(window);
    UnregisterClassW(cls.lpszClassName, cls.hInstance);
    return painted;
}
