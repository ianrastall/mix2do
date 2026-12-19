#include <mix2do/version.hpp>

#include "version_config.hpp"

std::string_view mix2do::version() noexcept
{
    return MIX2DO_PROJECT_VERSION;
}
