#pragma once

#include <mix2do/core.h>

#include <memory>
#include <string_view>

// Ownership for the objects of core.h.
namespace mix2do::native {

struct Free {
    void operator()(MixCore* p) const noexcept { mix_destroy(p); }
    void operator()(MixLibrary* p) const noexcept { mix_library_free(p); }
    void operator()(MixProject* p) const noexcept { mix_project_free(p); }
    void operator()(MixText* p) const noexcept { mix_text_free(p); }
    void operator()(MixBeats* p) const noexcept { mix_beats_free(p); }
};

using Core = std::unique_ptr<MixCore, Free>;
using Library = std::unique_ptr<MixLibrary, Free>;
using Project = std::unique_ptr<MixProject, Free>;
using Text = std::unique_ptr<MixText, Free>;
using Beats = std::unique_ptr<MixBeats, Free>;

inline std::string_view view(MixStr s) noexcept
{
    return { reinterpret_cast<const char*>(s.data), s.size };
}

}
