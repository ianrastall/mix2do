add_executable(cli main.cpp)
set_target_properties(cli PROPERTIES OUTPUT_NAME mix2do-cli)
target_link_libraries(cli PRIVATE core)
titania_set_warnings(cli)
