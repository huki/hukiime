cmake_minimum_required(VERSION 3.16)
project(hukiime-qt-immodule)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_AUTOMOC ON)

find_package(Qt6 REQUIRED COMPONENTS Core Gui Widgets)

# Need private headers for QPlatformInputContext
find_package(Qt6 REQUIRED COMPONENTS GuiPrivate)

add_library(hukiime-qt-immodule MODULE
    hukiime_input_context.cpp
    hukiime_plugin.cpp
)

target_link_libraries(hukiime-qt-immodule
    Qt6::Core
    Qt6::Gui
    Qt6::Widgets
    Qt6::GuiPrivate
)

# Install to Qt6 plugin directory
install(TARGETS hukiime-qt-immodule
    LIBRARY DESTINATION ${QT6_INSTALL_PLUGINS}/platforminputcontexts
)

# ── unit tests ─────────────────────────────────────────────────────────────
# The test TU includes the plugin source directly (single-TU access to statics
# and private state), so this target does not recompile hukiime_input_context.c.
# No display and no daemon: offscreen platform + socketpair fake daemon.
find_package(Qt6 REQUIRED COMPONENTS Test)
enable_testing()

# Header listed so AUTOMOC generates moc_hukiime_input_context.cpp for this
# target too (the class' Q_OBJECT metaobject; it is not compiled twice).
add_executable(test_qt_unit test_qt_unit.cpp hukiime_input_context.h)
target_link_libraries(test_qt_unit
    Qt6::Test
    Qt6::Core
    Qt6::Gui
    Qt6::Widgets
    Qt6::GuiPrivate
)

add_test(NAME qt_unit COMMAND test_qt_unit)
set_tests_properties(qt_unit PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen")
