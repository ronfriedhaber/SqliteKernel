#include <stddef.h>
#include <stdint.h>

void *memcpy(void *restrict dest, const void *restrict src, size_t size) {
    unsigned char *out = dest;
    const unsigned char *in = src;
    for (size_t i = 0; i < size; ++i) out[i] = in[i];
    return dest;
}

void *memmove(void *dest, const void *src, size_t size) {
    unsigned char *out = dest;
    const unsigned char *in = src;
    if ((uintptr_t)out > (uintptr_t)in) {
        while (size != 0) {
            --size;
            out[size] = in[size];
        }
    } else {
        for (size_t i = 0; i < size; ++i) out[i] = in[i];
    }
    return dest;
}

void *memset(void *dest, int value, size_t size) {
    unsigned char *out = dest;
    for (size_t i = 0; i < size; ++i) out[i] = (unsigned char)value;
    return dest;
}

int memcmp(const void *a, const void *b, size_t size) {
    const unsigned char *left = a, *right = b;
    for (size_t i = 0; i < size; ++i) {
        if (left[i] != right[i]) return left[i] - right[i];
    }
    return 0;
}

void *memchr(const void *data, int value, size_t size) {
    const unsigned char *bytes = data;
    for (size_t i = 0; i < size; ++i) {
        if (bytes[i] == (unsigned char)value) return (void *)(bytes + i);
    }
    return NULL;
}

size_t strlen(const char *text) {
    size_t len = 0;
    while (text[len] != '\0') ++len;
    return len;
}

int strcmp(const char *a, const char *b) {
    while (*a != '\0' && *a == *b) {
        ++a;
        ++b;
    }
    return (unsigned char)*a - (unsigned char)*b;
}

int strncmp(const char *a, const char *b, size_t size) {
    for (size_t i = 0; i < size; ++i) {
        if (a[i] != b[i] || a[i] == '\0') return (unsigned char)a[i] - (unsigned char)b[i];
    }
    return 0;
}

char *strchr(const char *text, int value) {
    do {
        if ((unsigned char)*text == (unsigned char)value) return (char *)text;
    } while (*text++ != '\0');
    return NULL;
}

char *strrchr(const char *text, int value) {
    const char *match = NULL;
    do {
        if ((unsigned char)*text == (unsigned char)value) match = text;
    } while (*text++ != '\0');
    return (char *)match;
}

size_t strspn(const char *text, const char *accept) {
    size_t len = 0;
    while (text[len] != '\0' && strchr(accept, text[len])) ++len;
    return len;
}

size_t strcspn(const char *text, const char *reject) {
    size_t len = 0;
    while (text[len] != '\0' && !strchr(reject, text[len])) ++len;
    return len;
}

double fabs(double value) {
    // x86-64 uses IEEE 754 binary64. Clear its sign bit.
    union { double value; uint64_t bits; } number = { .value = value };
    number.bits &= UINT64_C(0x7fffffffffffffff);
    return number.value;
}
