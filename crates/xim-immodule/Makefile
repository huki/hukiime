CFLAGS  = -O2 -Wall -Wextra -Wno-unused-parameter -D_GNU_SOURCE
LDFLAGS = -lxcb-imdkit -lxcb-util -lxcb -lX11 -lcairo

im-hukiime-xim: im-hukiime-xim.c
	$(CC) $(CFLAGS) -o $@ $< $(LDFLAGS)

test_xim_client: test_xim_client.c
	$(CC) $(CFLAGS) -o $@ $< $(LDFLAGS)

# test_xim_unit: unit tests for the adapter's pure/state layer. It includes
# im-hukiime-xim.c with main renamed, so no X display and no daemon needed.
test_xim_unit: test_xim_unit.c im-hukiime-xim.c
	$(CC) $(CFLAGS) -o $@ $< $(LDFLAGS)

test: test_xim_unit
	./test_xim_unit

all: im-hukiime-xim test_xim_client

clean:
	rm -f im-hukiime-xim test_xim_client test_xim_unit

.PHONY: clean all test
