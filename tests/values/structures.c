// Structures that the functions of Windows receive: on the stack, in a variable
// of the program, and through a function that only has their address.
#include <windows.h>
#include <stdio.h>

RECT last;
int width;

__attribute__((noinline)) void grow(RECT *r)
{
    r->right++;
    r->bottom += 2;
}

__attribute__((noinline)) int run(char *command)
{
    STARTUPINFOA start;
    PROCESS_INFORMATION made;
#ifdef _WIN64
    // As new compilers do: the first field is written on its own.
    __stosq((unsigned long long *)((char *)&start + 8), 0, sizeof start / 8 - 1);
#else
    ZeroMemory(&start, sizeof start);
#endif
    start.cb = sizeof start;
    start.dwFlags = STARTF_USESHOWWINDOW;
    if (!CreateProcessA(NULL, command, NULL, NULL, FALSE, 0, NULL, NULL, &start, &made))
        return 1;
    WaitForSingleObject(made.hProcess, INFINITE);
    CloseHandle(made.hThread);
    return 0;
}

__attribute__((noinline)) int list(const char *pattern)
{
    WIN32_FIND_DATAA found;
    int total = 0;
    HANDLE search = FindFirstFileA(pattern, &found);
    if (search == INVALID_HANDLE_VALUE)
        return -1;
    do {
        if (!(found.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY)) {
            puts(found.cFileName);
            total += found.nFileSizeLow;
        }
    } while (FindNextFileA(search, &found));
    FindClose(search);
    return total;
}

int main(int argc, char **argv)
{
    MSG message;
    HKEY key = argc > 2 ? HKEY_CURRENT_USER : NULL;
    GetWindowRect(GetDesktopWindow(), &last);
    grow(&last);
    width = last.right - last.left;
    if (run(argv[0]) || list("*.c") == 3)
        return 1;
    while (GetMessageA(&message, NULL, 0, 0))
        DispatchMessageA(&message);
    return (int)message.wParam + RegFlushKey(key);
}
