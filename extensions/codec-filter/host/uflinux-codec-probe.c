/*
 * uflinux-codec-probe - report which video codecs this machine can decode in
 * hardware, as a single JSON object.
 *
 * Part of the UFLinux Firefox packaging (extensions/codec-filter). It is the
 * native-messaging host for the "codec-filter@uflinux" extension and is also
 * runnable by hand:
 *
 *   uflinux-codec-probe              native-messaging mode (framed stdio)
 *   uflinux-codec-probe --selftest   print the JSON to stdout, always exit 0
 *
 * Two independent probes are combined:
 *
 *   1. VAAPI. drmGetDevices2() finds the DRM devices; for each one that has a
 *      render node we open the node, vaGetDisplayDRM() + vaInitialize() it and
 *      ask the driver which decode profiles it implements. The candidate driver
 *      names come from the *_drv_video.so files actually installed under
 *      the dri directories, because libva exposes no public enumeration API.
 *
 *   2. V4L2 mem2m. Every /dev/videoN that exposes both a capture and an output
 *      queue (the mem2m signature - the UAPI has no V4L2_CAP_M2M macro) is
 *      enumerated with VIDIOC_ENUM_FMT for compressed-codec pixel formats.
 *
 * Everything is best-effort: a failure anywhere only shortens the lists, and the
 * process always exits 0, so a broken driver can never break browsing.
 *
 * POSIX only. Links libdrm and libva (pkg-config libdrm libva). No GLib.
 */

#define _GNU_SOURCE

#include <ctype.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

/* xf86drm.h pulls in drm.h; this is the pair pkg-config libdrm provides. */
#include <xf86drm.h>
#include <va/va.h>
#include <va/va_drm.h>
#include <linux/videodev2.h>

/* ------------------------------------------------------------------ plumbing */

/*
 * Output is built in a single growable buffer. Nothing here has to be fast; it
 * has to be unable to overflow. Once oom is set the buffer stops growing and the
 * caller emits a minimal valid document instead.
 */
typedef struct {
	char  *data; /* NUL-terminated */
	size_t len;
	size_t cap;
	int    oom;
} Buf;

static void buf_init(Buf *b)
{
	b->data = NULL;
	b->len = 0;
	b->cap = 0;
	b->oom = 0;
}

static void buf_addf(Buf *b, const char *fmt, ...)
	__attribute__((format(printf, 2, 3)));

static void buf_addf(Buf *b, const char *fmt, ...)
{
	va_list ap;
	char   *chunk = NULL;
	int     n;

	if (b->oom)
		return;

	va_start(ap, fmt);
	n = vasprintf(&chunk, fmt, ap);
	va_end(ap);
	if (n < 0 || chunk == NULL) {
		b->oom = 1;
		return;
	}

	if (b->len + (size_t)n + 1 > b->cap) {
		size_t want = (b->len + (size_t)n + 1) * 2;
		char  *grown = realloc(b->data, want);
		if (grown == NULL) {
			free(chunk);
			b->oom = 1;
			return;
		}
		b->data = grown;
		b->cap = want;
	}

	memcpy(b->data + b->len, chunk, (size_t)n + 1);
	b->len += (size_t)n;
	free(chunk);
}

/*
 * JSON string escaping for short, controlled values (paths, PCI ids, card
 * names). Non-printable bytes become \u escapes so the document stays valid JSON
 * even with a driver that puts junk in v4l2_capability.
 */
static void buf_add_json_string(Buf *b, const char *s)
{
	const char *p;

	if (s == NULL)
		s = "";

	buf_addf(b, "\"");
	for (p = s; *p != '\0'; p++) {
		unsigned char c = (unsigned char)*p;
		switch (c) {
		case '"':
			buf_addf(b, "\\\"");
			break;
		case '\\':
			buf_addf(b, "\\\\");
			break;
		case '\n':
			buf_addf(b, "\\n");
			break;
		case '\r':
			buf_addf(b, "\\r");
			break;
		case '\t':
			buf_addf(b, "\\t");
			break;
		default:
			if (c < 0x20 || c == 0x7f)
				buf_addf(b, "\\u%04x", c);
			else
				buf_addf(b, "%c", c);
		}
	}
	buf_addf(b, "\"");
}

/* Growable list of finished device objects, joined with ",\n" on output. */
typedef struct {
	char **items;
	size_t n;
	size_t cap;
} DevList;

static void devlist_init(DevList *l)
{
	l->items = NULL;
	l->n = 0;
	l->cap = 0;
}

/* Takes ownership of `json`; NULL means "nothing to add". */
static void devlist_add(DevList *l, char *json)
{
	char **grown;

	if (json == NULL)
		return;
	if (l->n == l->cap) {
		size_t want = l->cap ? l->cap * 2 : 8;
		grown = realloc(l->items, want * sizeof(*grown));
		if (grown == NULL) {
			free(json);
			return;
		}
		l->items = grown;
		l->cap = want;
	}
	l->items[l->n++] = json;
}

static void devlist_free(DevList *l)
{
	size_t i;

	for (i = 0; i < l->n; i++)
		free(l->items[i]);
	free(l->items);
	l->items = NULL;
	l->n = 0;
	l->cap = 0;
}

/* --------------------------------------------------------------- codec table */

/*
 * Codec families, spelled exactly as in codecs.json and in the JSON this program
 * emits. Theora is deliberately absent: no VAAPI or V4L2 decoder reports it, and
 * the extension always allows it as a software baseline, so there is nothing to
 * probe.
 */
enum family {
	FAM_H264 = 0,
	FAM_VP8,
	FAM_VP9_0,
	FAM_VP9_1,
	FAM_VP9_2,
	FAM_AV1,
	FAM_HEVC,
	FAM_COUNT
};

static const char *const family_name[FAM_COUNT] = {
	"h264",
	"vp8",
	"vp9.0",
	"vp9.1",
	"vp9.2",
	"av01",
	"hevc"
};

/* How a family was found, for the per-device "via" lists. */
#define VIA_VAAPI (1u << 0)
#define VIA_V4L2  (1u << 1)

static void via_list(Buf *b, unsigned int mask)
{
	int first = 1;

	buf_addf(b, "[");
	if (mask & VIA_VAAPI) {
		buf_addf(b, "\"vaapi\"");
		first = 0;
	}
	if (mask & VIA_V4L2)
		buf_addf(b, "%s\"v4l2\"", first ? "" : ", ");
	buf_addf(b, "]");
}

/* Emits `"h264": ["vaapi"], ...` lines (no trailing comma) for `local`. */
static void emit_codec_map(Buf *out, unsigned int local, unsigned int via)
{
	int first = 1;
	int i;

	for (i = 0; i < FAM_COUNT; i++) {
		if (!(local & (1u << (unsigned)i)))
			continue;
		buf_addf(out, "%s        \"%s\": ", first ? "" : ",\n", family_name[i]);
		via_list(out, via);
		first = 0;
	}
	if (!first)
		buf_addf(out, "\n");
}

/* --------------------------------------------------------------- VAAPI probe */

/*
 * libva has no "list the installed drivers" call, so we look for the driver
 * objects and derive the vaSetDriverName() argument from the file name:
 * i965_drv_video.so -> "i965", iHD_drv_video.so -> "iHD".
 */
static const char *const dri_dirs[] = {
	"/usr/lib/dri",                 /* Alpine, Debian, Arch       */
	"/usr/lib64/dri",               /* Fedora, openSUSE           */
	"/usr/libexec/dri",             /* split-usr layouts          */
	"/usr/lib/x86_64-linux-gnu/dri" /* Debian multiarch           */
};

#define MAX_DRIVERS 16

#define DRIVER_SUFFIX "_drv_video.so"
#define DRIVER_SUFFIX_LEN (sizeof(DRIVER_SUFFIX) - 1)

struct driver_candidate {
	char name[64];  /* argument for vaSetDriverName() */
	char path[256]; /* the object we found, kept for debugging */
};

static struct driver_candidate drivers[MAX_DRIVERS];
static int num_drivers;

static void collect_drivers_from(const char *dir)
{
	DIR *d;
	struct dirent *ent;

	d = opendir(dir);
	if (d == NULL)
		return;

	while ((ent = readdir(d)) != NULL && num_drivers < MAX_DRIVERS) {
		size_t len = strlen(ent->d_name);
		size_t namelen;
		int seen = 0;
		int i;

		if (len <= DRIVER_SUFFIX_LEN ||
		    strcmp(ent->d_name + len - DRIVER_SUFFIX_LEN, DRIVER_SUFFIX) != 0)
			continue;

		namelen = len - DRIVER_SUFFIX_LEN;
		if (namelen >= sizeof(drivers[0].name))
			continue;

		/* The same driver can exist in more than one lib directory. */
		for (i = 0; i < num_drivers; i++) {
			if (strlen(drivers[i].name) == namelen &&
			    strncmp(drivers[i].name, ent->d_name, namelen) == 0) {
				seen = 1;
				break;
			}
		}
		if (seen)
			continue;

		memcpy(drivers[num_drivers].name, ent->d_name, namelen);
		drivers[num_drivers].name[namelen] = '\0';
		if (snprintf(drivers[num_drivers].path, sizeof(drivers[num_drivers].path),
			     "%s/%s", dir, ent->d_name) < 0)
			continue;
		num_drivers++;
	}

	closedir(d);
}

/*
 * When several drivers can initialise the same node, the first one wins, so
 * order matters: the hardware-specific drivers come first, then everything else
 * alphabetically. That keeps generic or software drivers ("d3d12", "sw") from
 * shadowing a real vendor driver for the same card.
 */
static int driver_rank(const char *name)
{
	static const char *const preferred[] = {
		"iHD", "i965", "radeonsi", "amdgpu", "nouveau", "r600", "vmwgfx", "virtio_gpu"
	};
	size_t i;

	for (i = 0; i < sizeof(preferred) / sizeof(preferred[0]); i++) {
		if (strcmp(name, preferred[i]) == 0)
			return (int)i;
	}
	return (int)(sizeof(preferred) / sizeof(preferred[0]));
}

static int driver_compare(const void *a, const void *b)
{
	const struct driver_candidate *da = a;
	const struct driver_candidate *db = b;
	int ra = driver_rank(da->name);
	int rb = driver_rank(db->name);

	if (ra != rb)
		return ra - rb;
	return strcmp(da->name, db->name);
}

static void collect_drivers(void)
{
	size_t i;

	for (i = 0; i < sizeof(dri_dirs) / sizeof(dri_dirs[0]); i++)
		collect_drivers_from(dri_dirs[i]);

	/* readdir() order is filesystem-dependent; sort so the driver we settle
	 * on (the first that initialises) is the same on every machine. */
	if (num_drivers > 1)
		qsort(drivers, (size_t)num_drivers, sizeof(drivers[0]), driver_compare);
}

/*
 * Video decode is VAEntrypointVLD. (The task brief names VAEntrypointVideoDec
 * and VAEntrypointSLicedata; neither exists in any released libva header.)
 */
static const VAEntrypoint decode_entrypoints[] = {
	VAEntrypointVLD
};

struct profile_probe {
	VAProfile   profile;
	enum family family;
};

/*
 * Only profiles that mean "this machine can decode this stream". HEVC and AV1
 * are reported when present so the options page can show them, but codecs.json
 * keeps them denied by default unless the probe actually found them.
 */
/*
 * VAProfileH264Baseline is deprecated in libva (superseded by
 * VAProfileH264ConstrainedBaseline) but old drivers implement only it, so it is
 * still worth querying. Silence the deprecation warning for this table only.
 */
#if defined(__GNUC__)
#pragma GCC diagnostic ignored "-Wdeprecated-declarations"
#endif
static const struct profile_probe profile_probes[] = {
	{ VAProfileH264Baseline,            FAM_H264  },
	{ VAProfileH264Main,                FAM_H264  },
	{ VAProfileH264High,                FAM_H264  },
	{ VAProfileH264ConstrainedBaseline, FAM_H264  },
	{ VAProfileH264High10,              FAM_H264  },
	{ VAProfileVP8Version0_3,           FAM_VP8   },
	{ VAProfileVP9Profile0,             FAM_VP9_0 },
	{ VAProfileVP9Profile1,             FAM_VP9_1 },
	{ VAProfileVP9Profile2,             FAM_VP9_2 },
	{ VAProfileVP9Profile3,             FAM_VP9_2 },
	{ VAProfileAV1Profile0,             FAM_AV1   },
	{ VAProfileAV1Profile1,             FAM_AV1   },
	{ VAProfileHEVCMain,                FAM_HEVC  },
	{ VAProfileHEVCMain10,              FAM_HEVC  },
	{ VAProfileHEVCMain12,              FAM_HEVC  },
	{ VAProfileHEVCMain422_10,          FAM_HEVC  },
	{ VAProfileHEVCMain444,             FAM_HEVC  },
};

/* libva prints driver complaints to stderr. That cannot corrupt the JSON (which
 * goes to stdout) but it is noise in a user's terminal, so route it away. */
static void va_quiet_cb(void *user_context, const char *message)
{
	(void)user_context;
	(void)message;
}

static int profile_list_contains(const VAProfile *list, int count, VAProfile want)
{
	int i;

	for (i = 0; i < count; i++) {
		if (list[i] == want)
			return 1;
	}
	return 0;
}

static int entrypoint_is_decode(VAEntrypoint entrypoint)
{
	size_t i;

	for (i = 0; i < sizeof(decode_entrypoints) / sizeof(decode_entrypoints[0]); i++) {
		if (entrypoint == decode_entrypoints[i])
			return 1;
	}
	return 0;
}

/*
 * Open one render node, initialise `driver_hint` on it, and report the families
 * it can decode. On success `*found` gains those families and a device object is
 * appended to `devices`. Returns 1 when the node was usable with that driver.
 */
static int probe_vaapi_device(const char *node, const char *driver_hint,
			      const char *pci, unsigned int *found, DevList *devices)
{
	VADisplay display;
	VADisplay initialised = NULL;
	int major = 0, minor = 0;
	int max_profiles;
	int max_entrypoints;
	VAProfile *profiles = NULL;
	VAEntrypoint *entrypoints = NULL;
	int num_profiles = 0;
	unsigned int local = 0;
	size_t i;
	int ok = 0;
	int fd = open(node, O_RDWR | O_CLOEXEC);

	if (fd < 0)
		return 0;

	display = vaGetDisplayDRM(fd);
	if (display == NULL)
		goto out;

	vaSetErrorCallback(display, va_quiet_cb, NULL);
	vaSetInfoCallback(display, va_quiet_cb, NULL);

	if (driver_hint != NULL && driver_hint[0] != '\0') {
		char name[64];
		/* vaSetDriverName takes a non-const char * but does not keep it;
		 * the value is an identifier derived from our own glob. */
		if (snprintf(name, sizeof(name), "%s", driver_hint) < (int)sizeof(name))
			(void)vaSetDriverName(display, name);
	}

	if (vaInitialize(display, &major, &minor) != VA_STATUS_SUCCESS)
		goto out;
	initialised = display;

	max_profiles = vaMaxNumProfiles(display);
	max_entrypoints = vaMaxNumEntrypoints(display);
	if (max_profiles <= 0 || max_entrypoints <= 0)
		goto out;

	profiles = calloc((size_t)max_profiles, sizeof(*profiles));
	entrypoints = calloc((size_t)max_entrypoints, sizeof(*entrypoints));
	if (profiles == NULL || entrypoints == NULL)
		goto out;

	num_profiles = max_profiles;
	if (vaQueryConfigProfiles(display, profiles, &num_profiles) != VA_STATUS_SUCCESS)
		goto out;
	if (num_profiles > max_profiles)
		num_profiles = max_profiles;

	for (i = 0; i < sizeof(profile_probes) / sizeof(profile_probes[0]); i++) {
		int num_entrypoints;
		int k;

		if (!profile_list_contains(profiles, num_profiles, profile_probes[i].profile))
			continue;

		/* A listed profile is not enough: some drivers advertise profiles
		 * they only implement for encode. Require a decode entrypoint. */
		num_entrypoints = max_entrypoints;
		if (vaQueryConfigEntrypoints(display, profile_probes[i].profile,
					     entrypoints, &num_entrypoints) != VA_STATUS_SUCCESS)
			continue;
		if (num_entrypoints > max_entrypoints)
			num_entrypoints = max_entrypoints;

		for (k = 0; k < num_entrypoints; k++) {
			if (entrypoint_is_decode(entrypoints[k])) {
				local |= 1u << (unsigned)profile_probes[i].family;
				break;
			}
		}
	}

	ok = 1;

	/* Report the device even when it decodes nothing, so the options page can
	 * show that the GPU was seen at all. */
	{
		Buf out_buf;

		buf_init(&out_buf);
		buf_addf(&out_buf, "    {\n");
		buf_addf(&out_buf, "      \"kind\": \"vaapi\",\n");
		buf_addf(&out_buf, "      \"node\": ");
		buf_add_json_string(&out_buf, node);
		buf_addf(&out_buf, ",\n      \"driver\": ");
		buf_add_json_string(&out_buf, driver_hint != NULL ? driver_hint : "");
		buf_addf(&out_buf, ",\n      \"bus\": \"pci\",\n");
		buf_addf(&out_buf, "      \"pci\": ");
		buf_add_json_string(&out_buf, pci != NULL ? pci : "");
		buf_addf(&out_buf, ",\n      \"libva\": \"%d.%d\",\n", major, minor);
		if (local != 0) {
			buf_addf(&out_buf, "      \"codecs\": {\n");
			emit_codec_map(&out_buf, local, VIA_VAAPI);
			buf_addf(&out_buf, "      }\n");
		} else {
			buf_addf(&out_buf, "      \"codecs\": {}\n");
		}
		buf_addf(&out_buf, "    }");
		if (!out_buf.oom)
			devlist_add(devices, out_buf.data);
		else
			free(out_buf.data);
	}

	*found |= local;

out:
	free(profiles);
	free(entrypoints);
	if (initialised != NULL)
		(void)vaTerminate(initialised); /* does not close the fd we passed in */
	close(fd);
	return ok;
}

/* --------------------------------------------------------------- V4L2 probe */

struct fourcc_probe {
	unsigned int fourcc;
	enum family    family;
};

static const struct fourcc_probe fourcc_probes[] = {
	{ V4L2_PIX_FMT_H264,      FAM_H264  },
	{ V4L2_PIX_FMT_VP8,       FAM_VP8   },
	{ V4L2_PIX_FMT_VP9,       FAM_VP9_0 },
	{ V4L2_PIX_FMT_AV1_FRAME, FAM_AV1   },
	{ V4L2_PIX_FMT_HEVC,      FAM_HEVC  },
};

/*
 * The UAPI has no V4L2_CAP_M2M. A mem2m decoder exposes both a capture and an
 * output queue on the same node, which is exactly this pair of capability bits
 * (single- and multi-planar variants).
 */
static int caps_is_mem2m(unsigned int caps)
{
	unsigned int single = V4L2_CAP_VIDEO_CAPTURE | V4L2_CAP_VIDEO_OUTPUT |
			      V4L2_CAP_STREAMING;
	unsigned int multi = V4L2_CAP_VIDEO_CAPTURE_MPLANE | V4L2_CAP_VIDEO_OUTPUT_MPLANE |
			     V4L2_CAP_STREAMING;

	if ((caps & single) == single)
		return 1;
	if ((caps & multi) == multi)
		return 1;
	return 0;
}

static enum v4l2_buf_type mem2m_capture_type(unsigned int caps)
{
	if (caps & V4L2_CAP_VIDEO_CAPTURE_MPLANE)
		return V4L2_BUF_TYPE_VIDEO_CAPTURE_MPLANE;
	return V4L2_BUF_TYPE_VIDEO_CAPTURE;
}

/*
 * Enumerate the compressed formats one mem2m node offers. Appends a device
 * object to `devices` and the families it offers to `found`. Returns 1 for a
 * mem2m node, whether or not it offers any codec we know about.
 */
static int probe_v4l2_node(const char *node, unsigned int *found, DevList *devices)
{
	struct v4l2_capability cap;
	struct v4l2_fmtdesc fmt;
	unsigned int local = 0;
	unsigned int index;
	int is_m2m = 0;
	int fd = open(node, O_RDWR | O_CLOEXEC);

	if (fd < 0)
		return 0;

	memset(&cap, 0, sizeof(cap));
	if (ioctl(fd, VIDIOC_QUERYCAP, &cap) < 0)
		goto out;

	is_m2m = caps_is_mem2m(cap.capabilities);
	if (!is_m2m)
		goto out;

	memset(&fmt, 0, sizeof(fmt));
	fmt.type = mem2m_capture_type(cap.capabilities);
	for (index = 0;; index++) {
		size_t p;

		fmt.index = index;
		if (ioctl(fd, VIDIOC_ENUM_FMT, &fmt) < 0)
			break;

		/* An emulated format means the kernel does the work in software,
		 * which is not hardware decode and must not be advertised. */
		if (fmt.flags & V4L2_FMT_FLAG_EMULATED)
			continue;

		for (p = 0; p < sizeof(fourcc_probes) / sizeof(fourcc_probes[0]); p++) {
			if (fmt.pixelformat == fourcc_probes[p].fourcc)
				local |= 1u << (unsigned)fourcc_probes[p].family;
		}
	}

	{
		Buf out_buf;

		buf_init(&out_buf);
		buf_addf(&out_buf, "    {\n");
		buf_addf(&out_buf, "      \"kind\": \"v4l2-mem2m\",\n");
		buf_addf(&out_buf, "      \"node\": ");
		buf_add_json_string(&out_buf, node);
		buf_addf(&out_buf, ",\n      \"name\": ");
		buf_add_json_string(&out_buf, (const char *)cap.card);
		buf_addf(&out_buf, ",\n      \"driver\": ");
		buf_add_json_string(&out_buf, (const char *)cap.driver);
		buf_addf(&out_buf, ",\n      \"bus\": \"platform\",\n");
		buf_addf(&out_buf, "      \"pci\": \"\",\n");
		if (local != 0) {
			buf_addf(&out_buf, "      \"codecs\": {\n");
			emit_codec_map(&out_buf, local, VIA_V4L2);
			buf_addf(&out_buf, "      }\n");
		} else {
			buf_addf(&out_buf, "      \"codecs\": {}\n");
		}
		buf_addf(&out_buf, "    }");
		if (!out_buf.oom)
			devlist_add(devices, out_buf.data);
		else
			free(out_buf.data);
	}

	*found |= local;

out:
	close(fd);
	return is_m2m;
}

/* -------------------------------------------------------------- device walk */

static void pci_id_string(char *dst, size_t size, const drmDevice *dev)
{
	if (dev->bustype == DRM_BUS_PCI && dev->deviceinfo.pci != NULL) {
		const drmPciDeviceInfoPtr pci = dev->deviceinfo.pci;

		snprintf(dst, size, "%04x:%04x:%04x:%04x",
			 pci->vendor_id, pci->device_id, pci->subvendor_id, pci->subdevice_id);
	} else {
		dst[0] = '\0';
	}
}

static void probe_drm_devices(unsigned int *mask, DevList *devices)
{
	drmDevicePtr found[16];
	int count;
	int i;

	/*
	 * The brief asks for DRM_NODE | DRM_CAPABLE flags. libdrm has no such
	 * macros: drmGetDevices2() accepts only DRM_DEVICE_GET_PCI_REVISION and
	 * rejects any other bit with -EINVAL, and it already returns only
	 * devices the caller can use. Node availability is therefore filtered
	 * below on available_nodes instead.
	 */
	count = drmGetDevices2(0, found, (int)(sizeof(found) / sizeof(found[0])));
	if (count <= 0)
		return;

	for (i = 0; i < count; i++) {
		drmDevice *dev = found[i];
		const char *node;
		char pci[64];
		int driver;

		if (dev == NULL)
			continue;
		if (!(dev->available_nodes & (1u << DRM_NODE_RENDER)))
			continue;

		node = dev->nodes[DRM_NODE_RENDER];
		if (node == NULL)
			continue;

		pci_id_string(pci, sizeof(pci), dev);

		if (num_drivers == 0) {
			/* No *_drv_video.so found: let libva choose. */
			probe_vaapi_device(node, NULL, pci, mask, devices);
			continue;
		}

		/*
		 * Try each installed driver against this node and keep the first
		 * that initialises. Trying them all would report phantom
		 * capabilities from a driver that is installed but not bound to
		 * this card (e.g. i965 and iHD both present for one Intel GPU).
		 */
		for (driver = 0; driver < num_drivers; driver++) {
			if (probe_vaapi_device(node, drivers[driver].name, pci, mask, devices))
				break;
		}
	}

	drmFreeDevices(found, count);
}

static void probe_v4l2_devices(unsigned int *mask, DevList *devices)
{
	DIR *dir;
	struct dirent *ent;

	dir = opendir("/dev");
	if (dir == NULL)
		return;

	while ((ent = readdir(dir)) != NULL) {
		char path[64];

		if (strncmp(ent->d_name, "video", 5) != 0)
			continue;
		if (!isdigit((unsigned char)ent->d_name[5]))
			continue;

		if (snprintf(path, sizeof(path), "/dev/%s", ent->d_name) < 0)
			continue;

		probe_v4l2_node(path, mask, devices);
	}

	closedir(dir);
}

/* ------------------------------------------------------------------ JSON out */

static char *build_json(DevList *devices, unsigned int mask, const char *error)
{
	Buf doc;
	size_t i;
	int first = 1;

	buf_init(&doc);
	buf_addf(&doc, "{\n  \"devices\": [\n");
	for (i = 0; i < devices->n; i++)
		buf_addf(&doc, "%s%s", first ? "" : ",\n", devices->items[i]);
	first = 1;
	buf_addf(&doc, "\n  ],\n  \"codecs\": {");

	for (i = 0; i < (size_t)FAM_COUNT; i++) {
		if (!(mask & (1u << (unsigned)i)))
			continue;
		buf_addf(&doc, "%s\n    \"%s\": true", first ? "" : ",", family_name[i]);
		first = 0;
	}
	buf_addf(&doc, "%s  },\n", first ? "" : "\n");

	buf_addf(&doc, "  \"probed_at\": %lld", (long long)time(NULL));
	if (error != NULL)
		buf_addf(&doc, ",\n  \"error\": \"%s\"", error);
	buf_addf(&doc, "\n}\n");

	if (doc.oom) {
		char *fallback = NULL;

		free(doc.data);
		if (asprintf(&fallback,
			     "{\n  \"devices\": [],\n  \"codecs\": {},\n"
			     "  \"probed_at\": %lld,\n  \"error\": \"out of memory\"\n}\n",
			     (long long)time(NULL)) < 0)
			return NULL;
		return fallback;
	}
	return doc.data;
}

static char *probe_all(void)
{
	DevList devices;
	unsigned int mask = 0;
	char *json;

	devlist_init(&devices);

	collect_drivers();
	probe_drm_devices(&mask, &devices);
	probe_v4l2_devices(&mask, &devices);

	/*
	 * Nothing opened at all is not the same answer as "opened, and no decode":
	 * /dev/dri/renderD128 exists but is not readable by the browser's user (the
	 * usual case on a machine without the `video` group), or there is no GPU, and
	 * in both cases the probe learned nothing. Reported as an error, the extension
	 * falls back to the bundled defaults; reported as a silent empty codec set it
	 * would be taken for a real observation and every hardware family denied, which
	 * leaves a working Ivy Bridge machine with VP8 only - the opposite of the point.
	 *
	 * A device that opened and then named no usable profile/entrypoint is left as a
	 * real (empty) observation: that is the driver's answer, not the probe's.
	 */
	json = build_json(&devices, mask,
			  devices.n == 0
			  ? "no DRM render node or V4L2 mem2mem device could be opened"
			  : NULL);
	devlist_free(&devices);
	return json;
}

/* ----------------------------------------------------------- native framing */

static int read_exact(int fd, void *p, size_t n)
{
	size_t got = 0;

	while (got < n) {
		ssize_t r = read(fd, (char *)p + got, n - got);
		if (r == 0)
			return 0; /* peer closed */
		if (r < 0) {
			if (errno == EINTR)
				continue;
			return -1;
		}
		got += (size_t)r;
	}
	return 1;
}

static int write_all(int fd, const void *p, size_t n)
{
	size_t put = 0;

	while (put < n) {
		ssize_t w = write(fd, (const char *)p + put, n - put);
		if (w < 0) {
			if (errno == EINTR)
				continue;
			return -1;
		}
		put += (size_t)w;
	}
	return 0;
}

#define MAX_MESSAGE (1024u * 1024u)

static const char *const k_fallback_json =
	"{\n  \"devices\": [],\n  \"codecs\": {},\n"
	"  \"probed_at\": 0,\n  \"error\": \"probe failed\"\n}\n";

/*
 * Native messaging: a 4-byte little-endian length, then that many bytes of
 * UTF-8 JSON. The request body is ignored - there is only one request,
 * {"probe": true} - but it must still be consumed.
 */
static int native_run(void)
{
	unsigned char header[4];
	uint32_t len;
	uint32_t out_len;
	char *doc;

	if (read_exact(STDIN_FILENO, header, 4) <= 0)
		return 0;

	len = (uint32_t)header[0] | ((uint32_t)header[1] << 8) |
	      ((uint32_t)header[2] << 16) | ((uint32_t)header[3] << 24);
	if (len > MAX_MESSAGE)
		len = MAX_MESSAGE; /* never trust the peer */

	if (len > 0) {
		char *skip = calloc(1, (size_t)len + 1);

		if (skip == NULL)
			return 0;
		if (read_exact(STDIN_FILENO, skip, len) < 0) {
			free(skip);
			return 0;
		}
		free(skip);
	}

	doc = probe_all();
	if (doc == NULL)
		doc = strdup(k_fallback_json);
	if (doc == NULL)
		return 0;

	out_len = (uint32_t)strlen(doc);
	header[0] = (unsigned char)(out_len & 0xff);
	header[1] = (unsigned char)((out_len >> 8) & 0xff);
	header[2] = (unsigned char)((out_len >> 16) & 0xff);
	header[3] = (unsigned char)((out_len >> 24) & 0xff);

	if (write_all(STDOUT_FILENO, header, 4) == 0)
		(void)write_all(STDOUT_FILENO, doc, out_len);

	free(doc);
	return 0;
}

/* --------------------------------------------------------------- entry point */

int main(int argc, char **argv)
{
	int selftest = 0;
	char *doc;
	int i;

	for (i = 1; i < argc; i++) {
		if (strcmp(argv[i], "--selftest") == 0)
			selftest = 1;
	}

	if (!selftest)
		return native_run();

	/*
	 * --selftest exists so CI can compile and run this without any GPU: the
	 * document is always printed and the exit status is always 0, so the
	 * test is "it produced parseable JSON", not "it found a decoder".
	 */
	doc = probe_all();
	if (doc == NULL)
		fputs(k_fallback_json, stdout);
	else {
		fputs(doc, stdout);
		free(doc);
	}
	fflush(stdout);
	return 0;
}
