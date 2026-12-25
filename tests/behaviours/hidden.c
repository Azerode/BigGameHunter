// Texts hidden in several ways. The comments give what must be found.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define KEEP __attribute__((noinline))

// "http://example.org/one"
static const unsigned char one[] = { 61, 33, 33, 37, 111, 122, 122, 48, 45, 52, 56, 37, 57, 48, 123, 58, 39, 50, 122, 58, 59, 48, 85 };
KEEP char *simple(const unsigned char *data) {
    static char out[64];
    int i = 0;
    do out[i] = data[i] ^ 0x55; while (out[i++]);
    return out;
}

// "connect 192.0.2.7:4444"
static const unsigned char two[] = { 16, 92, 13, 28, 0, 23, 7, 19, 82, 75, 87, 90, 67, 29, 81, 92, 82, 78, 71, 7, 87, 70 };
KEEP void repeated(char *out, const unsigned char *data, int size, const char *key) {
    int length = strlen(key);
    for (int i = 0; i < size; i++) out[i] = data[i] ^ key[i % length];
    out[size] = 0;
}

// "cmd.exe /c whoami", in its place
static unsigned char three[] = { 83, 163, 91, 169, 99, 251, 99, 57, 177, 83, 57, 243, 123, 179, 67, 163, 131, 56 };
KEEP char *turned(unsigned char *data) {
    for (unsigned char *p = data; ; p++) { *p = (*p >> 3 | *p << 5) - 7; if (!*p) break; }
    return (char *)data;
}

// "a longer secret, with RC4"
static const unsigned char four[] = { 75, 226, 108, 167, 124, 214, 233, 120, 148, 86, 5, 211, 178, 142, 29, 113, 244, 163, 228, 52, 246, 220, 131, 221, 181 };
KEEP char *rc4(const unsigned char *data, int size, const char *key, int length) {
    unsigned char s[256];
    char *out = malloc(size + 1);
    int i, j = 0;
    for (i = 0; i < 256; i++) s[i] = i;
    for (i = 0; i < 256; i++) { j = (j + s[i] + key[i % length]) & 255; unsigned char t = s[i]; s[i] = s[j]; s[j] = t; }
    i = j = 0;
    for (int n = 0; n < size; n++) {
        i = (i + 1) & 255; j = (j + s[i]) & 255;
        unsigned char t = s[i]; s[i] = s[j]; s[j] = t;
        out[n] = data[n] ^ s[(s[i] + s[j]) & 255];
    }
    out[size] = 0;
    return out;
}

// "first entry", "second entry" and "third entry", by number
static const unsigned char entries[3][16] = { { 71, 72, 83, 82, 85, 1, 68, 79, 85, 83, 88, 33 }, { 82, 68, 66, 78, 79, 69, 1, 68, 79, 85, 83, 88, 33 }, { 85, 73, 72, 83, 69, 1, 68, 79, 85, 83, 88, 33 } };
KEEP void entry(int number, char *out) {
    for (int i = 0; i < 16; i++) out[i] = entries[number][i] ? entries[number][i] ^ 0x21 : 0;
}

// "wide text here", with two bytes for each letter
static const unsigned short five[] = { 23085, 23091, 23102, 23103, 23162, 23086, 23103, 23074, 23086, 23162, 23090, 23103, 23080, 23103, 23130 };
KEEP int letters(const unsigned short *text) { int n = 0; while (text[n]) n++; return n; }
KEEP int widened(unsigned short *out, const unsigned short *data) {
    int i = 0;
    do out[i] = data[i] ^ 0x5a5a; while (out[i++]);
    return letters(out);
}

// "/etc/built.conf", letter by letter
KEEP FILE *built(void) {
    volatile char name[16];
    name[0] = '/'; name[1] = 'e'; name[2] = 't'; name[3] = 'c'; name[4] = '/'; name[5] = 'b'; name[6] = 'u'; name[7] = 'i';
    name[8] = 'l'; name[9] = 't'; name[10] = '.'; name[11] = 'c'; name[12] = 'o'; name[13] = 'n'; name[14] = 'f'; name[15] = 0;
    return fopen((const char *)name, "r");
}

// "decrypted on the spot"
static const unsigned char six[] = { 119, 118, 112, 97, 106, 99, 103, 118, 119, 51, 124, 125, 51, 103, 123, 118, 51, 96, 99, 124, 103, 19 };
KEEP void spot(void) {
    char out[sizeof six];
    for (unsigned i = 0; i < sizeof six; i++) out[i] = six[i] ^ 0x13;
    puts(out);
}

int main(void) {
    char text[64];
    unsigned short more[64];
    puts(simple(one));
    repeated(text, two, sizeof two, "s3cret");
    puts(text);
    puts(turned(three));
    puts(rc4(four, sizeof four, "k3y!", 4));
    entry(0, text); puts(text);
    entry(1, text); puts(text);
    entry(2, text); puts(text);
    printf("%d\n", widened(more, five));
    spot();
    return built() != 0;
}
