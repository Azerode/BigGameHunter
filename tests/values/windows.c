// Functions of Windows whose parameters and results have named values.
#include <windows.h>

static LRESULT CALLBACK answer(HWND window, UINT message, WPARAM first, LPARAM second)
{
    switch (message) {
    case WM_PAINT:
        return 3;
    case WM_DESTROY:
        PostQuitMessage(0);
        return 0;
    case WM_COMMAND:
        return 7;
    }
    return DefWindowProcA(window, message, first, second);
}

static __attribute__((noinline)) HANDLE opened(const char *name, DWORD access)
{
    return CreateFileA(name, access, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
}

int main(int argc, char **argv)
{
    WNDCLASSA made = {0};
    made.lpfnWndProc = answer;
    RegisterClassA(&made);
    HANDLE file = opened(argv[0], argc > 1 ? GENERIC_READ : GENERIC_READ | GENERIC_WRITE);
    if (GetLastError() == ERROR_SHARING_VIOLATION)
        return 1;
    HKEY key;
    if (RegOpenKeyExA(HKEY_LOCAL_MACHINE, "Software", 0, KEY_READ | KEY_WOW64_64KEY, &key) == ERROR_SUCCESS)
        RegCloseKey(key);
    if (WaitForSingleObject(file, INFINITE) == WAIT_TIMEOUT)
        return 2;
    return MessageBoxA(NULL, "Go on?", "Question", MB_YESNO | MB_ICONWARNING) == IDYES;
}
