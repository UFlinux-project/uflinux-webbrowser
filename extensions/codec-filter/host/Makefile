# Hardware video decoder probe used by browser-media.
# Note the explicit -lva-drm: pkg-config's `libva` covers only libva.so itself,
# while vaGetDisplayDRM() — the only display constructor this probe uses — lives
# in libva-drm.so.

PREFIX      ?= /usr/local
BINDIR      ?= $(PREFIX)/bin
PROBE       := uflinux-codec-probe
ifeq ($(origin CC),default)
CC          := clang-23
endif
CC          ?= clang-23

PKG_CONFIG  ?= pkg-config
# pkg-config already points at the libdrm header dir (…/include/libdrm), which
# is what <xf86drm.h> needs in order to find <drm.h>.
# stderr is silenced so that targets which do not compile (clean, install)
# stay quiet on machines without the dev packages; a real build still fails
# loudly, just with the compiler's own message.
PKG_CFLAGS  := $(shell $(PKG_CONFIG) --cflags libdrm libva 2>/dev/null)
PKG_LIBS    := $(shell $(PKG_CONFIG) --libs libdrm libva 2>/dev/null) -lva-drm

CFLAGS      ?= -O2 -g
CFLAGS      += -std=c11 -D_POSIX_C_SOURCE=200809L -Wall -Wextra -Wno-unused-parameter
LDFLAGS     ?=

OBJS := uflinux-codec-probe.o

all: $(PROBE)

$(PROBE): $(OBJS)
	$(CC) $(CFLAGS) $(LDFLAGS) -o $@ $(OBJS) $(PKG_LIBS) -ldl

uflinux-codec-probe.o: uflinux-codec-probe.c vulkan-video.h
	$(CC) $(CFLAGS) $(PKG_CFLAGS) -c -o $@ $<

# Compile-and-run check that needs no GPU: prints the JSON it would advertise.
selftest: $(PROBE)
	./$(PROBE) --selftest | $(or $(PYTHON),python3) -m json.tool

install: all
	install -d $(DESTDIR)$(BINDIR)
	install -m 0755 $(PROBE) $(DESTDIR)$(BINDIR)/$(PROBE)

uninstall:
	$(RM) $(DESTDIR)$(BINDIR)/$(PROBE)

clean:
	$(RM) $(PROBE) $(OBJS)

.PHONY: all selftest install uninstall clean
