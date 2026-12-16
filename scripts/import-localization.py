#!/usr/bin/env python3
"""Copy Jellyfin's localization data into crates/foxden-core/data/localization.

- iso6392.txt and countries.json verbatim;
- Ratings/*.json combined into ratings.json (a list, file-name order);
- the LocalizationOption list of LocalizationManager.GetLocalizationOptions
  extracted into options.json;
- the server strings (Core/*.json) combined into strings.json, keyed by
  file name without `.json`.

Usage: import-localization.py <jellyfin server checkout> <output dir>
"""
import json
import os
import re
import shutil
import sys

server, out = sys.argv[1:3]
src = os.path.join(server, "Emby.Server.Implementations", "Localization")
os.makedirs(out, exist_ok=True)
for name in ("iso6392.txt", "countries.json"):
    shutil.copyfile(os.path.join(src, name), os.path.join(out, name))

ratings = []
for name in sorted(os.listdir(os.path.join(src, "Ratings"))):
    with open(os.path.join(src, "Ratings", name), encoding="utf-8-sig") as f:
        ratings.append(json.load(f))
with open(os.path.join(out, "ratings.json"), "w", encoding="utf-8") as f:
    json.dump(ratings, f, ensure_ascii=False, indent=1)
    f.write("\n")

manager = open(os.path.join(src, "LocalizationManager.cs"), encoding="utf-8-sig").read()
body = manager.split("GetLocalizationOptions()")[1].split("}")[0]
options = [
    {"Name": name, "Value": value}
    for name, value in re.findall(r'new LocalizationOption\("([^"]*)", "([^"]*)"\)', body)
]
with open(os.path.join(out, "options.json"), "w", encoding="utf-8") as f:
    json.dump(options, f, ensure_ascii=False, indent=1)
    f.write("\n")
strings = {}
for name in sorted(os.listdir(os.path.join(src, "Core"))):
    if name.endswith(".json"):
        with open(os.path.join(src, "Core", name), encoding="utf-8-sig") as f:
            strings[name[: -len(".json")]] = json.load(f)
with open(os.path.join(out, "strings.json"), "w", encoding="utf-8") as f:
    json.dump(strings, f, ensure_ascii=False, indent=0, sort_keys=True)
    f.write("\n")
print(f"{len(ratings)} rating systems, {len(options)} options, {len(strings)} string tables")
