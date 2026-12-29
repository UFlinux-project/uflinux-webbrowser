"""Collect the private Fedora runtime of the browser and its dynamically loaded plugins."""

import locale
import platform
import re
import shutil
import subprocess as sp
import sys
from pathlib import Path

LIB = Path("/usr/lib64")
# Fedora follows the architecture's PT_INTERP convention even on aarch64,
# where the loader lives in lib and the shared libraries live in lib64.
LOADER = {
    "x86_64": Path("/usr/lib64/ld-linux-x86-64.so.2"),
    "aarch64": Path("/usr/lib/ld-linux-aarch64.so.1"),
}
# These libraries are opened at runtime and are absent from DT_NEEDED.
PLUGINS = [
    "libnss3.so",
    "libnssutil3.so",
    "libsmime3.so",
    "libsoftokn3.so",
    "libfreebl3.so",
    "libfreeblpriv3.so",
    "libnssckbi.so",
    "libnsssysinit.so",
    "libpulse.so.0",
    "libasound.so.2",
    "libXss.so.1",
    "libEGL.so.1",
    "libEGL_mesa.so.0",
    "libGLESv2.so.2",
    "libGL.so.1",
    "libGLX_mesa.so.0",
    "libva.so.2",
    "libva-drm.so.2",
    "libva-wayland.so.2",
    "libgbm.so.1",
]


def libraries(release, program):
    loader = LOADER[platform.machine()]
    files = {loader.name: loader.resolve(strict=True)}

    def add(name, path):
        path = path.resolve(strict=True)
        if name == loader.name and path == files[name]:
            return
        if not path.is_relative_to(LIB) or files.setdefault(name, path) != path:
            raise ValueError(f"Unexpected or conflicting library {name} at {path}")

    for name in PLUGINS:
        add(name, LIB / name)
    for path in LIB.glob("libgallium-*.so"):
        add(path.name, path)
    for path in (LIB / "dri").glob("*.so"):
        add(path.resolve().name, path)
    # ldd reports the complete dependency tree. Run only on our own executables,
    # verified CEF inputs and Fedora's signed RPM contents in the build container.
    bundled = {p.resolve() for p in release.glob("*.so*")}
    binaries = [program / "webbrowser", program / "uflinux-codec-probe", release / "chrome_sandbox"]
    for path in [*binaries, *bundled, *set(files.values())]:
        output = sp.check_output(["ldd", path], text=True)
        for line in output.splitlines():
            if "not found" in line:
                raise ValueError(f"{path}: {line}")
            match = re.match(r"\s*(\S+) => (/\S+) ", line)
            if match and Path(match[2]).resolve() not in bundled:
                add(match[1], Path(match[2]))
    return files


def notices(files, out):
    out.mkdir(parents=True)
    records = sp.check_output(
        [
            "rpm",
            "-qf",
            "--qf",
            "%{NAME}\t%{NEVRA}\t%{SOURCERPM}\t%{LICENSE}\\n",
            *sorted(set(files)),
        ],
        text=True,
    )
    lines = sorted(set(records.splitlines()))
    (out / "packages.tsv").write_text("\n".join(lines) + "\n")
    names = [line.split("\t")[0] for line in lines]
    for name in sp.check_output(["rpm", "-q", "--licensefiles", *names], text=True).splitlines():
        source = Path(name)
        if source.is_file() and source.is_relative_to("/usr/share/licenses"):
            target = out / source.relative_to("/usr/share/licenses")
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)


def locales(directory):
    # Alpine has no glibc locale archive. Keep gettext's locale name while
    # sharing the neutral UTF-8 data for number/date formatting in the preview.
    shutil.copytree("/usr/lib/locale/C.utf8", directory / "C.utf8")
    names = {name.split(".")[0] for name in locale.locale_alias.values()}
    names.update(p.stem for p in Path("po").glob("*.po"))
    for name in sorted(names):
        if re.fullmatch(r"[a-z]{2,3}(_[A-Z]{2})?(@[a-z]+)?", name):
            base, sep, modifier = name.partition("@")
            (directory / (base + ".utf8" + sep + modifier)).symlink_to("C.utf8")


def collect(sdk, program):
    release = sdk / "Release"
    runtime = release / "runtime"
    runtime.mkdir()
    files = libraries(release, program)
    for name, path in files.items():
        shutil.copy2(path, runtime / name)
    for path in LIB.glob("lib*.chk"):
        if (runtime / path.with_suffix(".so").name).exists():
            shutil.copy2(path, runtime / path.name)
    (runtime / "dri").mkdir()
    for path in (LIB / "dri").glob("*.so"):
        (runtime / "dri" / path.name).symlink_to("../" + path.resolve().name)
    shutil.copy2("/usr/share/glvnd/egl_vendor.d/50_mesa.json", runtime)
    locales(runtime / "locale")
    notices(files.values(), sdk / "licenses")
    print(f"Bundled {len(files)} private libraries for {platform.machine()}")


if __name__ == "__main__":
    collect(Path(sys.argv[1]), Path(sys.argv[2]))
