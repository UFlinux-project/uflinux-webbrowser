"""Repack audited abuild output without access to the release key."""
from pathlib import Path
import apk3

for source in sorted(Path('/in').glob('*.apk')):
    apk3.pack(source, Path('/out') / source.name, apk='/bin/apk3')
