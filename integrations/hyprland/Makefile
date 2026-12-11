CXX ?= c++
PKG_CONFIG ?= pkg-config
PACKAGES := hyprland wayland-server xkbcommon libeis-1.0
CXXFLAGS ?= -O2 -g
NO_GNU_UNIQUE := $(shell $(CXX) -fno-gnu-unique -x c++ -fsyntax-only /dev/null >/dev/null 2>&1 && printf '%s' -fno-gnu-unique)

.PHONY: all
all: zdesk-hyprland.so

zdesk-hyprland.so: input.cpp Makefile
	$(CXX) -shared -fPIC -std=c++23 $(CXXFLAGS) $(NO_GNU_UNIQUE) $(shell $(PKG_CONFIG) --cflags $(PACKAGES)) $< -o $@ $(shell $(PKG_CONFIG) --libs $(PACKAGES))
