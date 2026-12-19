add_library(core_c SHARED src/mix2do_c.cpp include/mix2do_c.h)
set_target_properties(core_c PROPERTIES
    OUTPUT_NAME mix2do_c
    CXX_VISIBILITY_PRESET hidden
    VISIBILITY_INLINES_HIDDEN ON
)
target_include_directories(core_c PUBLIC include)
target_compile_definitions(core_c PRIVATE MIX2DO_C_BUILD)
target_link_libraries(core_c PRIVATE core)
titania_set_warnings(core_c WARNINGS_AS_ERRORS)
