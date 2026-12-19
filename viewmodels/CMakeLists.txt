add_library(viewmodels STATIC
    src/main_view_model.cpp include/mix2do/main_view_model.hpp
    src/beat_grid.cpp include/mix2do/beat_grid.hpp
    src/models.cpp include/mix2do/models.hpp
)
target_include_directories(viewmodels PUBLIC include)
target_link_libraries(viewmodels PUBLIC Qt6::Core Qt6::Gui PUBLIC core PRIVATE mix2do_bridge)
set_target_properties(viewmodels PROPERTIES AUTOMOC ON)
titania_set_warnings(viewmodels)
