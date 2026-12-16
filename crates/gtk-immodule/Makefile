CC = gcc
PKG_CONFIG = pkg-config

GTK_CFLAGS = $(shell $(PKG_CONFIG) --cflags gtk+-3.0)
GTK_LIBS = $(shell $(PKG_CONFIG) --libs gtk+-3.0)

CFLAGS = -Wall -Wextra -fPIC -O2 $(GTK_CFLAGS)
LDFLAGS = -shared $(GTK_LIBS)

TARGET = im-hukiime.so
SRC = im-hukiime.c

GTK_VERSION = $(shell $(PKG_CONFIG) --variable=gtk_binary_version gtk+-3.0)
IMMODULE_DIR = /usr/lib/x86_64-linux-gnu/gtk-3.0/$(GTK_VERSION)/immodules

.PHONY: all clean install test

all: $(TARGET)

$(TARGET): $(SRC)
	$(CC) $(CFLAGS) $(LDFLAGS) -o $@ $<

# Unit tests: include the module source in a test TU and link as a normal
# program (no display, no daemon: the socketpair fake stands in).
test_gtk_unit: test_gtk_unit.c $(SRC)
	$(CC) -Wall -Wextra -O2 $(GTK_CFLAGS) -o $@ test_gtk_unit.c $(shell $(PKG_CONFIG) --libs gtk+-3.0)

test: test_gtk_unit
	./test_gtk_unit

install: $(TARGET)
	install -d $(IMMODULE_DIR)
	install -m 755 $(TARGET) $(IMMODULE_DIR)/
	gtk-query-immodules-3.0 --update-cache

clean:
	rm -f $(TARGET) test_gtk_unit
