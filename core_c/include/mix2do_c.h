#ifndef MIX2DO_C_H
#define MIX2DO_C_H

/* Mix2DO C ABI. Strings are UTF-8. Every function returns a status and never throws. */

#include <stddef.h>
#include <stdint.h>

#if defined(_WIN32)
#if defined(MIX2DO_C_BUILD)
#define MIX2DO_API __declspec(dllexport)
#else
#define MIX2DO_API __declspec(dllimport)
#endif
#define MIX2DO_CALL __cdecl
#else
#define MIX2DO_API __attribute__((visibility("default")))
#define MIX2DO_CALL
#endif

#ifdef __cplusplus
#define MIX2DO_NOEXCEPT noexcept
extern "C" {
#else
#define MIX2DO_NOEXCEPT
#endif

/* Status codes never change meaning. */
typedef int32_t mix2do_status;
enum {
    MIX2DO_OK = 0,
    MIX2DO_INVALID_ARGUMENT = 1,
    MIX2DO_BUFFER_TOO_SMALL = 2,
    MIX2DO_INTERNAL_ERROR = 3
};

/* Increases with every incompatible change to this header. */
MIX2DO_API mix2do_status MIX2DO_CALL mix2do_get_abi_version(uint32_t* version) MIX2DO_NOEXCEPT;

/* required receives the byte count including the NUL. Pass NULL and zero to query it. */
MIX2DO_API mix2do_status MIX2DO_CALL mix2do_get_version(char* buffer, size_t capacity, size_t* required) MIX2DO_NOEXCEPT;

/* The UTF-8 message for the most recent failed call on this thread, or an empty string.
   Valid until the next call on this thread. */
MIX2DO_API const char* MIX2DO_CALL mix2do_last_error(void) MIX2DO_NOEXCEPT;

#ifdef __cplusplus
}
#endif

#endif
