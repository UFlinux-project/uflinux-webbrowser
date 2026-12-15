"""Generate native WebExtension catalogs only in the XPI staging directory."""
import gettext
import io
import json
from pathlib import Path
import subprocess
import sys

source = Path(__file__).parent
messages = json.loads((source / "messages.json").read_text())

locales = json.loads((source / "locales.json").read_text())
(Path(sys.argv[1]) / "locales.json").write_text(json.dumps(locales, ensure_ascii=False))
for language, metadata in locales.items():
    catalog = gettext.NullTranslations()
    if language != "en":
        data = subprocess.check_output(["msgfmt", "--check", "-o", "-", source / (language + ".po")])
        catalog = gettext.GNUTranslations(io.BytesIO(data))
        parent = {"ca@valencia": "ca", "sr@ije": "sr", "zh_HK": "zh_TW"}.get(language)
        if not parent and "_" in language and language not in {"az_IR", "zh_CN", "zh_TW"}:
            parent = language.split("_")[0]
        if parent and (source / f"{parent}.po").is_file():
            data = subprocess.check_output(["msgfmt", "-o", "-", source / f"{parent}.po"])
            catalog.add_fallback(gettext.GNUTranslations(io.BytesIO(data)))
    target = Path(sys.argv[1]) / "_locales" / metadata["tag"].replace("-", "_") / "messages.json"
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(json.dumps({key: {"message": catalog.gettext(text)}
                                  for key, text in messages.items()}, ensure_ascii=False))
