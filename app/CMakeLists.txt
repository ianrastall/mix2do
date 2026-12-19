titania_add_app(app
    OUTPUT_NAME Mix2DO
    DISPLAY_NAME "Mix2DO"
    ICON resources/app.ico
    SOURCES main.cpp main_window.cpp main_window.hpp
)
target_link_libraries(app PRIVATE viewmodels)
