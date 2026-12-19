add_executable(core_tests core/version_test.cpp)
target_link_libraries(core_tests PRIVATE core Catch2::Catch2WithMain)
titania_set_warnings(core_tests)
add_test(NAME core.version COMMAND core_tests)

add_executable(core_c_tests core_c/version_test.c)
target_link_libraries(core_c_tests PRIVATE core_c)
titania_set_warnings(core_c_tests)
add_test(NAME c_abi.version COMMAND core_c_tests)

add_test(NAME core.rust COMMAND ${MIX2DO_CARGO} test --workspace --locked ${MIX2DO_CARGO_PROFILE_FLAG})
add_test(NAME core.lint COMMAND ${MIX2DO_CARGO} clippy --workspace --all-targets --locked ${MIX2DO_CARGO_PROFILE_FLAG} -- -D warnings)
add_test(NAME core.format COMMAND ${MIX2DO_CARGO} fmt --all --check)
set_tests_properties(core.rust core.lint core.format PROPERTIES WORKING_DIRECTORY "${PROJECT_SOURCE_DIR}")
set_tests_properties(core.rust core.lint PROPERTIES RESOURCE_LOCK cargo)

add_test(NAME cli.version COMMAND "${MIX2DO_RUST_CLI}" --version)
set_tests_properties(cli.version PROPERTIES PASS_REGULAR_EXPRESSION "^mix2do-cli ${PROJECT_VERSION}")

if(TITANIA_BUILD_GUI)
    add_executable(viewmodel_tests viewmodels/main_view_model_test.cpp viewmodels/beat_grid_test.cpp)
    target_link_libraries(viewmodel_tests PRIVATE viewmodels core Catch2::Catch2)
    titania_set_warnings(viewmodel_tests)
    add_test(NAME viewmodels.main COMMAND viewmodel_tests)
    titania_qt_test_environment(viewmodels.main)

    find_package(Qt6 REQUIRED COMPONENTS Test)
    add_executable(timeline_tests app/timeline_test.cpp ../app/timeline_view.cpp ../app/timeline_view.hpp
        ../app/status_icon.cpp ../app/status_icon.hpp)
    set_target_properties(timeline_tests PROPERTIES AUTOMOC ON)
    target_include_directories(timeline_tests PRIVATE ../app)
    target_link_libraries(timeline_tests PRIVATE viewmodels titania::ui Qt6::Widgets Qt6::Test Catch2::Catch2)
    titania_set_warnings(timeline_tests)
    add_test(NAME app.timeline COMMAND timeline_tests)
    titania_qt_test_environment(app.timeline)

    titania_add_smoke_test(app)
    titania_add_style_check("${PROJECT_SOURCE_DIR}/app" "${PROJECT_SOURCE_DIR}/viewmodels")
endif()
