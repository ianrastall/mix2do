add_executable(core_tests core/version_test.cpp)
target_link_libraries(core_tests PRIVATE core Catch2::Catch2WithMain)
titania_set_warnings(core_tests)
add_test(NAME core.version COMMAND core_tests)

add_executable(core_c_tests core_c/version_test.c)
target_link_libraries(core_c_tests PRIVATE core_c)
titania_set_warnings(core_c_tests)
add_test(NAME c_abi.version COMMAND core_c_tests)

add_test(NAME cli.version COMMAND cli --version)
set_tests_properties(cli.version PROPERTIES PASS_REGULAR_EXPRESSION "^mix2do-cli ${PROJECT_VERSION}")

if(TITANIA_BUILD_GUI)
    add_executable(viewmodel_tests viewmodels/main_view_model_test.cpp)
    target_link_libraries(viewmodel_tests PRIVATE viewmodels core Catch2::Catch2)
    titania_set_warnings(viewmodel_tests)
    add_test(NAME viewmodels.main COMMAND viewmodel_tests)
    titania_qt_test_environment(viewmodels.main)

    titania_add_smoke_test(app)
    titania_add_style_check("${PROJECT_SOURCE_DIR}/app" "${PROJECT_SOURCE_DIR}/viewmodels")
endif()
