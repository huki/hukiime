CFLAGS  = -O2 -Wall -Wextra -Wno-unused-parameter -D_GNU_SOURCE
LDFLAGS = -lxcb-imdkit -lxcb-util -lxcb -lX11 -lcairo

im-hukiime-xim: im-hukiime-xim.c
	$(CC) $(CFLAGS) -o $@ $< $(LDFLAGS)

test_xim_client: test_xim_client.c
	$(CC) $(CFLAGS) -o $@ $< $(LDFLAGS)

all: im-hukiime-xim test_xim_client

clean:
	rm -f im-hukiime-xim test_xim_client

.PHONY: clean all
