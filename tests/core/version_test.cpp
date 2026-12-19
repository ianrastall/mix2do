#include <mix2do/version.hpp>

#include <catch2/catch_test_macros.hpp>

TEST_CASE("core publishes the release version")
{
    const auto version = mix2do::version();
    REQUIRE_FALSE(version.empty());
    REQUIRE(version.find_first_not_of("0123456789.") == std::string_view::npos);
    REQUIRE(version.find('.') != std::string_view::npos);
}
