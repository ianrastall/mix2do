#include <mix2do_c.h>

#include <stdio.h>
#include <string.h>

#define CHECK(condition) do { \
    if (!(condition)) { \
        fprintf(stderr, "Line %d: %s (%s)\n", __LINE__, #condition, mix2do_last_error()); \
        return 1; \
    } \
} while (0)

int main(void)
{
    uint32_t abi_version = 0;
    size_t required = 0;
    char version[64] = "";

    CHECK(mix2do_get_abi_version(NULL) == MIX2DO_INVALID_ARGUMENT);
    CHECK(mix2do_last_error()[0] != '\0');
    CHECK(mix2do_get_abi_version(&abi_version) == MIX2DO_OK);
    CHECK(abi_version >= 1 && mix2do_last_error()[0] == '\0');

    CHECK(mix2do_get_version(NULL, 0, &required) == MIX2DO_OK);
    CHECK(required > 1 && required <= sizeof(version));
    CHECK(mix2do_get_version(version, required - 1, &required) == MIX2DO_BUFFER_TOO_SMALL);
    CHECK(version[0] == '\0' && mix2do_last_error()[0] != '\0');
    CHECK(mix2do_get_version(version, required, &required) == MIX2DO_OK);
    CHECK(strlen(version) + 1 == required && mix2do_last_error()[0] == '\0');
    return 0;
}
