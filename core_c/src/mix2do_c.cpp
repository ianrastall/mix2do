#include <mix2do_c.h>

#include <mix2do/version.hpp>

#include <cstring>

namespace {

constexpr uint32_t abiVersion = 1;
thread_local const char* lastError = "";

mix2do_status fail(mix2do_status status, const char* message) noexcept
{
    lastError = message;
    return status;
}

}

mix2do_status MIX2DO_CALL mix2do_get_abi_version(uint32_t* version) noexcept
{
    lastError = "";
    if (!version) {
        return fail(MIX2DO_INVALID_ARGUMENT, "An ABI version output is required.");
    }
    *version = abiVersion;
    return MIX2DO_OK;
}

mix2do_status MIX2DO_CALL mix2do_get_version(char* buffer, size_t capacity, size_t* required) noexcept
{
    lastError = "";
    if (!required || (!buffer && capacity != 0)) {
        return fail(MIX2DO_INVALID_ARGUMENT, "Provide a size output and a valid buffer or zero capacity.");
    }

    const auto version = mix2do::version();
    *required = version.size() + 1;
    if (!buffer) {
        return MIX2DO_OK;
    }
    if (capacity < *required) {
        return fail(MIX2DO_BUFFER_TOO_SMALL, "The version buffer is too small.");
    }

    std::memcpy(buffer, version.data(), version.size());
    buffer[version.size()] = '\0';
    return MIX2DO_OK;
}

const char* MIX2DO_CALL mix2do_last_error(void) noexcept
{
    return lastError;
}
