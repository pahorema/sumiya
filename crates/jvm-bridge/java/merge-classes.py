"""Merge class lists recorded with -XX:DumpLoadedClassList into classes.lst.

usage: python merge-classes.py recorded.lst... > classes.lst
"""
import re
import sys

seen = {}
for name in sys.argv[1:]:
    with open(name, encoding="utf-8") as lines:
        for line in lines:
            line = line.strip()
            # Classes of the recorded extensions, and comments.
            if not line or line.startswith("#") or " source: " in line:
                continue
            line = re.sub(r" id: \d+.*$", "", line)
            if line.startswith(("keiyoushi/", "eu/kanade/tachiyomi/extension/")):
                continue
            seen.setdefault(line)
sys.stdout.reconfigure(encoding="utf-8", newline="\n")
print("\n".join(seen))
