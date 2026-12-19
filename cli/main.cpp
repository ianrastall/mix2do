#include <mix2do/version.hpp>

#include <cstdio>
#include <print>
#include <string_view>

int main(int argc, char* argv[])
{
    const std::string_view command = argc > 1 ? argv[1] : "";
    if (command == "--version") {
        std::println("mix2do-cli {}", mix2do::version());
        return 0;
    }
    std::println(stderr, "Usage: mix2do-cli --version");
    return command.empty() || command == "--help" ? 0 : 2;
}
