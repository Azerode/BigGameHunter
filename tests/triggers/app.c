// A small program with windows. Each command calls functions of its own.
#include <windows.h>
#include <stdio.h>
#define KEEP __attribute__((noinline))

static const char *colours[] = { "red", "green", "blue" };
static int (*const steps[])(int);
static int counter;
static HINSTANCE instance;

KEEP static int step_one(int n) { return n * 3 + 1; }
KEEP static int step_two(int n) { return n ^ 0x55; }
static int (*const steps[])(int) = { step_one, step_two };

KEEP static void log_line(const char *text) { FILE *f = fopen("app.log", "a"); if (f) { fputs(text, f); fclose(f); } }
KEEP static void open_document(HWND w) { log_line("open"); SetWindowTextA(w, "document"); }
KEEP static int checksum(const char *text) { int h = 7; while (*text) h = h * 31 + *text++; return h; }
KEEP static void save_document(HWND w) { char line[40]; GetWindowTextA(w, line, sizeof line); wsprintfA(line, "%d", checksum(line)); log_line(line); }
KEEP static int run_steps(int n) { for (int i = 0; i < 2; i++) n = steps[i](n); return n; }
KEEP static void next_colour(HWND w) { counter = run_steps(counter); SetWindowTextA(w, colours[(unsigned)counter % 3]); }
KEEP static void print_page(HWND w) { MessageBeep(1); SetWindowTextA(w, "printing"); }
KEEP static void zoom(HWND w, int by) { counter += by; InvalidateRect(w, 0, 1); }
KEEP static void reset_settings(HWND w) { counter = 0; SetDlgItemTextA(w, 200, "default"); }
KEEP static void keep_settings(HWND w) { char t[20]; GetDlgItemTextA(w, 200, t, sizeof t); log_line(t); }
KEEP static void paint(HWND w) { PAINTSTRUCT p; BeginPaint(w, &p); EndPaint(w, &p); }

// A table like those of the Microsoft Foundation Classes.
KEEP static void from_table(void) { MessageBeep(2); }
struct entry { UINT message, detail, first, last; UINT_PTR kind; void (*function)(void); };
const struct entry *volatile table = (const struct entry[]) { { WM_COMMAND, 0, 46000, 46000, 57, from_table }, { 0 } };

static INT_PTR CALLBACK settings(HWND w, UINT message, WPARAM command, LPARAM more) {
    if (message == WM_INITDIALOG) return TRUE;
    if (message == WM_COMMAND && LOWORD(command) == IDOK) { keep_settings(w); EndDialog(w, 1); return TRUE; }
    if (message == WM_COMMAND && LOWORD(command) == 201) { reset_settings(w); return TRUE; }
    return FALSE;
}

static INT_PTR CALLBACK about(HWND w, UINT message, WPARAM command, LPARAM more) {
    if (message == WM_COMMAND && LOWORD(command) == IDOK) { EndDialog(w, 0); return TRUE; }
    return message == WM_INITDIALOG;
}

KEEP static void on_view(HWND w, int command) {
    switch (command) {
        case 45001: zoom(w, 1); break;
        case 45002: zoom(w, -1); break;
        case 45077: next_colour(w); break;
    }
}

static LRESULT CALLBACK window(HWND w, UINT message, WPARAM command, LPARAM more) {
    switch (message) {
        case WM_COMMAND:
            switch (LOWORD(command)) {
                case 40001: open_document(w); break;
                case 40002: save_document(w); break;
                case 40003: print_page(w); break;
                case 40004: DestroyWindow(w); break;
                case 40005: DialogBoxParamA(instance, MAKEINTRESOURCEA(102), w, settings, 0); break;
                case 40006: DialogBoxParamA(instance, "ABOUT", w, about, 0); break;
                case 40007: MessageBoxA(w, "No help yet", "Help", 0); break;
                default: on_view(w, LOWORD(command));
            }
            return 0;
        case WM_PAINT: paint(w); return 0;
        case WM_DESTROY: PostQuitMessage(0); return 0;
    }
    return DefWindowProcA(w, message, command, more);
}

int WINAPI WinMain(HINSTANCE i, HINSTANCE before, LPSTR line, int show) {
    WNDCLASSA c = { .lpfnWndProc = window, .hInstance = i, .lpszClassName = "app", .lpszMenuName = MAKEINTRESOURCEA(101) };
    MSG m;
    instance = i;
    RegisterClassA(&c);
    HWND w = CreateWindowA("app", "app", WS_OVERLAPPEDWINDOW, 0, 0, 300, 200, 0, 0, i, 0);
    HACCEL keys = LoadAcceleratorsA(i, MAKEINTRESOURCEA(103));
    ShowWindow(w, show);
    while (GetMessageA(&m, 0, 0, 0) > 0) if (!TranslateAcceleratorA(w, keys, &m)) { TranslateMessage(&m); DispatchMessageA(&m); }
    return 0;
}
