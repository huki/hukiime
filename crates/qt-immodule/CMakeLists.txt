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
