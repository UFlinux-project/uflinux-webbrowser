# Packaging Makefile for the UFLinux codec-filter extension.
#
# Plain make + Info-ZIP + POSIX shell. No build step: the extension itself is
# already plain HTML/CSS/JS, so "building" it means zipping a fixed set of files
# into a deterministic archive. `check-xpi` needs only python3; `check-startup`
# is the one target that needs node, and nothing that builds or installs the
# add-on runs it (the lint job does).
#
# Targets
#   make xpi               build a deterministic codec-filter@uflinux.xpi
#   make check-xpi         build it and verify the archive + manifest
#   make check-startup     run the background script's startup behaviour against
#                          stubbed WebExtension APIs (needs node)
#   make check-fallback    run the playback monitor's software-fallback decisions
#                          against a stubbed DOM (needs node)
#   make probe             build the native probe (delegates to host/)
#   make selftest-probe    compile and run the probe's --selftest
#   make install-probe     install the probe binary
#   make install-manifest  render + install the native-messaging manifest
#   make clean             remove build artefacts
#
# Variables
#   OUT         path of the produced xpi (default ./codec-filter@uflinux.xpi)
#   PREFIX      install prefix for the probe. The APKBUILD uses
#               PREFIX=/usr/lib/uflinux-webbrowser, so the binary lands at
#               /usr/lib/uflinux-webbrowser/bin/uflinux-codec-probe
#   DESTDIR     staging root, passed through to host/Makefile
#   DEST        directory the native-messaging manifest is installed into
#               (default /usr/lib/mozilla/native-messaging-hosts; the file is
#               named after the host, uflinux_codec_filter_host.json)
#   PROBE_PATH  absolute probe path baked into that manifest
#               (default $(PREFIX)/bin/uflinux-codec-probe)
#
# Set SOURCE_DATE_EPOCH (seconds since the epoch, e.g. abuild's build date)
# for reproducible archives: staged members are stamped with it and stored in
# sorted order without directory entries, so two builds of the same tree are
# byte-identical. Info-ZIP 3.0 does not read the variable itself, hence the
# explicit touch below.

PREFIX      ?= /usr/lib/uflinux-webbrowser
PROBE_PATH  ?= $(PREFIX)/bin/uflinux-codec-probe
DEST        ?= /usr/lib/mozilla/native-messaging-hosts
OUT         ?= $(CURDIR)/codec-filter@uflinux.xpi
PYTHON      ?= python3
NODE        ?= node
MAKEFLAGS   += --no-print-directory

EXT_ID    := codec-filter@uflinux
BUILD     := build
STAGE     := $(BUILD)/xpi-stage
PROBE_DIR := host

# Everything that belongs inside the xpi. host/ (the C probe and the native
# manifest template), test/ (the node harness) and this Makefile are packaging
# inputs, not content.
XPI_FILES := manifest.json codecs.json README.md strings.js background.js \
             content/bootstrap.js content/mediacapabilities.js content/sdp.js \
             content/playback.js content/fallback-relay.js \
             options/options.html options/options.js options/check.mp4 options/check.webm

all: xpi

# ---------------------------------------------------------------- xpi ------
xpi:
	@set -e; \
	for f in $(XPI_FILES); do \
		test -f "$$f" || { echo "xpi: missing $$f" >&2; exit 1; }; \
	done; \
	out='$(OUT)'; \
	case $$out in /*) ;; *) out=`pwd`/$$out ;; esac; \
	mkdir -p `dirname $$out`; \
	rm -rf $(STAGE); mkdir -p $(STAGE); \
	for f in $(XPI_FILES); do \
		mkdir -p $(STAGE)/`dirname $$f`; \
		cp -p "$$f" "$(STAGE)/$$f"; \
	done; \
	if test -n '$(SOURCE_DATE_EPOCH)'; then \
		ts=`date -u -d '@$(SOURCE_DATE_EPOCH)' +%Y%m%d%H%M.%S 2>/dev/null \
		  || date -u -r $(SOURCE_DATE_EPOCH) +%Y%m%d%H%M.%S 2>/dev/null \
		  || echo 202401010000.00`; \
		find $(STAGE) -exec touch -t "$$ts" {} + 2>/dev/null \
		  || find $(STAGE) -exec touch -t "$$ts" {} \;; \
	fi; \
	rm -f $$out; \
	( cd $(STAGE) && find . -type f | sed 's|^\./||' | LC_ALL=C sort \
	  | zip -X -9 $$out -@ >/dev/null ); \
	echo "wrote $$out"

# Verify the archive Firefox will load: valid zip, MV2 manifest with the
# right id at the root, and every expected member present.
check-xpi: xpi
	@$(PYTHON) -c "import json,sys,zipfile; \
	z=zipfile.ZipFile('$(OUT)'); \
	names=set(z.namelist()); \
	assert z.testzip() is None, 'corrupt member'; \
	m=json.loads(z.read('manifest.json')); \
	assert m['manifest_version']==2, 'not Manifest V2'; \
	g=m.get('browser_specific_settings',{}).get('gecko',{}) or m.get('applications',{}).get('gecko',{}); \
	assert g.get('id')=='$(EXT_ID)', 'bad extension id: %r' % g.get('id'); \
	want=set('$(XPI_FILES)'.split()); \
	assert want<=names, 'missing members: %s' % sorted(want-names); \
	assert not set(n for n in names if n.endswith('/')), 'directory entries present'; \
	print('\n'.join(sorted(names))); \
	print('ok: $(EXT_ID), %d members' % len(names))"
	#  * strict_min_version below 128 -> `world: MAIN` in content_scripts is a
	#    128+ feature. On an older browser the key is ignored, the scripts load in
	#    the isolated world, and every patched API patches the wrong world: the
	#    extension looks installed and filters nothing.
	@$(PYTHON) -c "import json,zipfile; \
	m=json.load(open('manifest.json')); \
	assert {'storage','nativeMessaging'}<=set(m['permissions']), 'missing permissions'; \
	cs=m['content_scripts'][0]; \
	assert cs.get('world')=='MAIN', 'content scripts are not MAIN world'; \
	min_=m['browser_specific_settings']['gecko']['strict_min_version']; \
	assert int(min_.split('.')[0])>=128, 'strict_min_version %s is below 128, which world:MAIN requires' % min_; \
	print('ok: permissions and strict_min_version consistent with world:MAIN')"
	# The content script's shipped default must be the catalogue's defaults, or a
	# document that loads before the probe answers filters with a list nobody
	# chose. Checked against the bytes inside the archive, not the working tree.
	@$(PYTHON) -c "import json,re,zipfile; \
	z=zipfile.ZipFile('$(OUT)'); \
	cat=json.loads(z.read('codecs.json')); \
	want=sorted(f['family'] for f in cat['families'] if f.get('default_allowed') or f.get('allow_without_hardware')); \
	src=z.read('content/bootstrap.js').decode('utf-8'); \
	m=re.search(r'DEFAULT_ALLOW_LIST = \[([^]]*)\]', src); \
	assert m, 'DEFAULT_ALLOW_LIST not found in the shipped content/bootstrap.js'; \
	got=sorted(re.findall(r'\"([a-z0-9.]+)\"', m.group(1))); \
	assert got==want, 'shipped default allow-list %s != codecs.json defaults %s' % (got, want); \
	print('ok: default allow-list matches codecs.json: %s' % ' '.join(want))"
	# The native host registration, which fails silently in the worst way. Firefox
	# looks the host up as "<name>.json" under native-messaging-hosts/ and validates
	# that name before it spawns anything - word characters only, with dots allowed
	# between them - so a hyphen (or a template and a background.js that disagree
	# about the name) makes sendNativeMessage() throw "Application not found": the
	# probe never runs, the options page says "built-in defaults", and AV1 and HEVC
	# are denied on machines that have the hardware for them. The browser logs
	# nothing the user will find, so this is the check that has to catch it.
	@$(PYTHON) -c "import json,re,zipfile; \
	z=zipfile.ZipFile('$(OUT)'); \
	m=re.search(r'var HOST = \"([^\"]+)\"', z.read('background.js').decode('utf-8')); \
	assert m, 'background.js: HOST constant not found'; \
	host=m.group(1); \
	assert re.match(r'^[A-Za-z0-9_]+(\.[A-Za-z0-9_]+)*$$', host), \
	  'native host name %r is not valid for Firefox, which allows letters, digits, underscores and dots only' % host; \
	tmpl=open('$(PROBE_DIR)/native-manifest.json.in').read(); \
	data=json.loads(tmpl.replace('\$${PROBE_PATH}', '/bin/true')); \
	fields={'name','description','path','type','allowed_extensions'}; \
	assert set(data)==fields, 'unexpected or missing native manifest fields: %s' % sorted(set(data)^fields); \
	assert data['path']=='/bin/true', 'native manifest must use the probe path placeholder'; \
	assert data['name']==host, 'the host is %r in native-manifest.json.in but %r in background.js' % (data['name'], host); \
	assert data['type']=='stdio', 'native manifest type %r is not stdio' % data['type']; \
	assert '$(EXT_ID)' in data.get('allowed_extensions',[]), 'native manifest does not allow $(EXT_ID)'; \
	print('ok: native host %s is named the same everywhere and Firefox would load it' % host)"
	# Two more mistakes that are invisible at runtime: a content script the manifest
	# names but the archive does not carry (the add-on installs, looks enabled, and
	# that piece never runs), and the localStorage key drifting apart between the
	# bootstrap that reads it and the playback monitor that writes a fallback into
	# it, which would leave a fallback writing a key nobody on the other end looks
	# at. Both worlds have to be present too: the monitor cannot reach browser.* and
	# the relay cannot see the page's answers, so either one alone filters nothing.
	@$(PYTHON) -c "import json,re,zipfile; \
	z=zipfile.ZipFile('$(OUT)'); \
	names=set(z.namelist()); \
	m=json.loads(z.read('manifest.json')); \
	scripts=[js for cs in m['content_scripts'] for js in cs['js']]; \
	missing=[s for s in scripts if s not in names]; \
	assert not missing, 'manifest content scripts missing from the archive: %s' % missing; \
	found=[re.search(r'STORAGE_KEY = \"([^\"]+)\"', z.read(f).decode('utf-8')) for f in ('content/bootstrap.js','content/playback.js')]; \
	assert all(found), 'STORAGE_KEY constant not found in both content/bootstrap.js and content/playback.js'; \
	assert len(set(g.group(1) for g in found))==1, 'the bootstrap and the playback monitor disagree about the localStorage key'; \
	worlds=set(cs.get('world','ISOLATED') for cs in m['content_scripts']); \
	assert worlds==set(['MAIN','ISOLATED']), 'the fallback needs a MAIN-world monitor and an ISOLATED-world uplink, got %s' % sorted(worlds); \
	print('ok: %d content scripts ship across %s, and the localStorage key agrees' % (len(scripts), '/'.join(sorted(worlds))))"

# ----------------------------------------------------------- behaviour ------
# What background.js does on a session start, against stubbed WebExtension APIs:
# how many times the host is spawned, how often codecs.json is read, and what is
# published before the probe answers. A missing node is an error rather than a
# silent skip, because these are the checks no browser is going to run for us.
check-startup:
	@command -v $(NODE) >/dev/null 2>&1 || { \
		echo "check-startup: $(NODE) not found; test/startup.js needs it" >&2; exit 1; }; \
	$(NODE) test/startup.js
	$(NODE) test/frame.js

# ------------------------------------------------------------- fallback ------
# What content/playback.js does when a player fails, against a stubbed DOM: which
# failures it reacts to and which it deliberately leaves alone (a hidden document, a
# network error, a DRM session, an unrendered preview), that it widens a codec list
# at most once per element, and that it asks for a reload at most once. A fallback
# that misfires is worse than no fallback at all, because the symptom the user sees
# is a page reloading for a reason nothing in the interface explains.
check-fallback:
	@command -v $(NODE) >/dev/null 2>&1 || { \
		echo "check-fallback: $(NODE) not found; test/fallback.js needs it" >&2; exit 1; }; \
	$(NODE) test/fallback.js

# -------------------------------------------------------------- probe ------
probe:
	$(MAKE) -C $(PROBE_DIR) all

selftest-probe:
	$(MAKE) -C $(PROBE_DIR) selftest

install-probe:
	$(MAKE) -C $(PROBE_DIR) install PREFIX=$(PREFIX) DESTDIR=$(DESTDIR)

# Render host/native-manifest.json.in (substitutes ${PROBE_PATH}) and install the
# result as $(DEST)/<host name>.json, i.e.
# $(DEST)/uflinux_codec_filter_host.json. host/Makefile reads that name out of the
# template, so it cannot disagree with the manifest's own "name".
install-manifest:
	$(MAKE) -C $(PROBE_DIR) install-manifest \
		PREFIX=$(PREFIX) PROBE_PATH=$(PROBE_PATH) \
		MANIFESTDIR=$(DEST) DESTDIR=$(DESTDIR)

clean:
	$(MAKE) -C $(PROBE_DIR) clean
	rm -rf $(BUILD)
	rm -f $(OUT)

.PHONY: all xpi check-xpi check-startup check-fallback probe selftest-probe \
	install-probe install-manifest clean
