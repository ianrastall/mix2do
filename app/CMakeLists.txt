titania_add_app(app
    OUTPUT_NAME Mix2DO
    DISPLAY_NAME "Mix2DO"
    ICON resources/app.ico
    SOURCES
        main.cpp
        inspector.cpp inspector.hpp
        main_window.cpp main_window.hpp
        message_strip.cpp message_strip.hpp
        status_icon.cpp status_icon.hpp
        timeline_view.cpp timeline_view.hpp
)
target_link_libraries(app PRIVATE viewmodels titania::ui_docking)
