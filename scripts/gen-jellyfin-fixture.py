#!/usr/bin/env python3
"""Generates the importer's fixture (Phase 18, ADR 0059): a Jellyfin
10.11.11 program data folder made by the official container over a small
library, in testdata/jellyfin-10.11/. With `--unstable`, the same from a
build of Jellyfin's development line (UNSTABLE_IMAGE, pinned: its schema
moves between builds), in testdata/jellyfin-unstable/.

- media/: the library (movies, a series, an album), copied from
  testdata/media with NFO files, so no metadata comes from the internet.
- program-data/: the container's /config after the run (jellyfin.db,
  config XML, root/default, metadata), without logs.
- answers/: what the Jellyfin API answered for each user afterwards
  (`<name>.json`), for comparisons with our server.

The container runs without a network; requests go through `podman exec`
and the container's curl. Usage: scripts/gen-jellyfin-fixture.py
[--unstable] (needs podman and the image: docker.io/jellyfin/jellyfin:10.11.11,
or UNSTABLE_IMAGE).
"""

import base64
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import urllib.parse
import zlib

UNSTABLE = "--unstable" in sys.argv[1:]
# The `unstable` tag of 2026-12-21 (build 2026122112).
UNSTABLE_IMAGE = ("docker.io/jellyfin/jellyfin@sha256:"
                  "b56132f44d30082387a7acfbd792c103bcac3c96c2a776b5fca67e3d620534aa")
IMAGE = UNSTABLE_IMAGE if UNSTABLE else "docker.io/jellyfin/jellyfin:10.11.11"
# The version the image must report: the development line's builds say
# what the next release will be.
VERSION = None if UNSTABLE else "10.11.11"
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SOURCE = os.path.join(ROOT, "testdata", "media")
OUT = os.path.join(ROOT, "testdata", "jellyfin-unstable" if UNSTABLE else "jellyfin-10.11")
CONTAINER = f"foxden-fixture-{os.getpid()}"
CLIENT = 'MediaBrowser Client="fixture", Device="fixture", DeviceId="fixture-device", Version="1.0"'

# (path under media/, file in testdata/media)
LIBRARY = [
    ("movies/Heat (1995)/Heat (1995).mkv", "h264_aac_subs.mkv"),
    ("movies/Sintel (2010)/Sintel (2010).mkv", "ass_vtt_subs.mkv"),
    ("movies/Sintel (2010)/Sintel (2010).en.srt", "ass_vtt_subs.2.srt"),
    ("movies/Big Buck Bunny (2008)/Big Buck Bunny (2008).mp4", "gpu_h264_aac.mp4"),
    ("shows/Fixture Show/Season 01/Fixture Show - S01E01.mkv", "keyframes_cues.mkv"),
    ("shows/Fixture Show/Season 01/Fixture Show - S01E02.mp4", "h264_aac.mp4"),
    ("shows/Fixture Show/Season 02/Fixture Show - S02E01.mkv", "ac3_51.mkv"),
    ("music/Fixture Artist/Fixture Album/01 - Flac Track.flac", "cover.flac"),
    ("music/Fixture Artist/Fixture Album/02 - Mp3 Track.mp3", "cbr_cover.mp3"),
    ("music/Fixture Artist/Fixture Album/03 - Aac Track.m4a", "aac_tags.m4a"),
]

NFO = {
    "movies/Heat (1995)/Heat (1995).nfo": """<?xml version="1.0" encoding="utf-8"?>
<movie>
  <title>Heat</title>
  <year>1995</year>
  <plot>A fixture movie.</plot>
  <mpaa>R</mpaa>
  <genre>Crime</genre>
  <genre>Drama</genre>
  <studio>Fixture Studio</studio>
  <tag>fixture</tag>
  <uniqueid type="tmdb" default="true">949</uniqueid>
  <uniqueid type="imdb">tt0113277</uniqueid>
  <actor><name>Fixture Actor</name><role>Lead</role><order>0</order></actor>
  <director>Fixture Director</director>
</movie>
""",
    "movies/Sintel (2010)/Sintel (2010).nfo": """<?xml version="1.0" encoding="utf-8"?>
<movie>
  <title>Sintel</title>
  <year>2010</year>
  <mpaa>PG-13</mpaa>
  <genre>Animation</genre>
  <uniqueid type="tmdb" default="true">45745</uniqueid>
  <actor><name>Fixture Actor</name><role>Guard</role><order>0</order></actor>
</movie>
""",
    "movies/Big Buck Bunny (2008)/Big Buck Bunny (2008).nfo": """<?xml version="1.0" encoding="utf-8"?>
<movie>
  <title>Big Buck Bunny</title>
  <year>2008</year>
  <mpaa>G</mpaa>
  <genre>Animation</genre>
  <genre>Comedy</genre>
  <uniqueid type="tmdb" default="true">10378</uniqueid>
</movie>
""",
    "shows/Fixture Show/tvshow.nfo": """<?xml version="1.0" encoding="utf-8"?>
<tvshow>
  <title>Fixture Show</title>
  <year>2020</year>
  <plot>A fixture series.</plot>
  <genre>Comedy</genre>
  <status>Continuing</status>
  <uniqueid type="tvdb" default="true">123456</uniqueid>
</tvshow>
""",
}


def podman(*args, input_bytes=None, check=True):
    """Runs podman, returning its stdout."""
    result = subprocess.run(
        ["podman", *args], input=input_bytes, capture_output=True, check=False
    )
    if check and result.returncode != 0:
        sys.exit(f"podman {args[0]} failed: {result.stderr.decode(errors='replace')}")
    return result.stdout


def api(method, path, body=None, token=None, raw=None, content_type="application/json"):
    """One request to the container's server; the decoded JSON answer
    (None for an empty one)."""
    auth = CLIENT + (f', Token="{token}"' if token else "")
    command = [
        "exec", "-i", CONTAINER, "curl", "-sS", "-X", method,
        "-H", f"Authorization: {auth}",
        "-H", f"Content-Type: {content_type}",
        "-w", "\n%{http_code}",
        "--data-binary", "@-",
        f"http://localhost:8096{path}",
    ]
    if raw is not None:
        data = raw
    elif body is not None:
        data = json.dumps(body).encode()
    else:
        data = b""
    output = podman(*command, input_bytes=data).decode()
    text, _, status = output.rpartition("\n")
    if not status.startswith("2"):
        sys.exit(f"{method} {path}: HTTP {status}: {text[:500]}")
    return json.loads(text) if text.strip() else None


def query(path, **parameters):
    """`path` with URL-encoded query parameters."""
    return f"{path}?{urllib.parse.urlencode(parameters)}"


def png(width, height, rgb):
    """A solid-colour PNG."""
    row = b"\x00" + bytes(rgb) * width
    pixels = zlib.compress(row * height)

    def chunk(kind, data):
        return (
            struct.pack(">I", len(data)) + kind + data
            + struct.pack(">I", zlib.crc32(kind + data))
        )

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
        + chunk(b"IDAT", pixels) + chunk(b"IEND", b"")
    )


def make_media(media):
    for path, name in LIBRARY:
        target = os.path.join(media, path)
        os.makedirs(os.path.dirname(target), exist_ok=True)
        shutil.copyfile(os.path.join(SOURCE, name), target)
    for path, text in NFO.items():
        with open(os.path.join(media, path), "w", encoding="utf-8") as file:
            file.write(text)


def wait_until(what, test, seconds=180):
    deadline = time.time() + seconds
    while time.time() < deadline:
        if test():
            return
        time.sleep(1)
    sys.exit(f"timed out waiting for {what}")


def healthy():
    result = subprocess.run(
        ["podman", "exec", CONTAINER, "curl", "-s", "http://localhost:8096/health"],
        capture_output=True, check=False,
    )
    return result.stdout.strip() == b"Healthy"


def scan_finished(token):
    tasks = api("GET", "/ScheduledTasks?isHidden=false", token=token)
    scan = next(task for task in tasks if task["Key"] == "RefreshLibrary")
    return scan["State"] == "Idle" and scan.get("LastExecutionResult") is not None


def library_options():
    """Options without internet fetchers, savers or background work."""
    return {
        "LibraryOptions": {
            "EnableRealtimeMonitor": False,
            "EnableChapterImageExtraction": False,
            "ExtractChapterImagesDuringLibraryScan": False,
            "EnableTrickplayImageExtraction": False,
            "ExtractTrickplayImagesDuringLibraryScan": False,
            "SaveLocalMetadata": False,
            "EnableInternetProviders": False,
            "MetadataSavers": [],
            "TypeOptions": [],
        }
    }


def by_name(items):
    return {item["Name"]: item for item in items}


def setup(admin_password, viewer_password):
    """The wizard, users, libraries, a scan and the state to import.
    Returns the tokens by user name."""
    api("POST", "/Startup/Configuration", {
        "UICulture": "en-US", "MetadataCountryCode": "US", "PreferredMetadataLanguage": "en",
    })
    api("GET", "/Startup/User")
    api("POST", "/Startup/User", {"Name": "admin", "Password": admin_password})
    api("POST", "/Startup/RemoteAccess", {"EnableRemoteAccess": True})
    api("POST", "/Startup/Complete")
    login = api("POST", "/Users/AuthenticateByName", {"Username": "admin", "Pw": admin_password})
    admin = login["AccessToken"]
    admin_id = login["User"]["Id"]

    for name, kind in [("Movies", "movies"), ("Shows", "tvshows"), ("Music", "music")]:
        path = query("/Library/VirtualFolders", name=name, collectionType=kind,
                     paths=f"/media/{kind if kind != 'tvshows' else 'shows'}",
                     refreshLibrary="false")
        api("POST", path, library_options(), token=admin)
    api("POST", "/Library/Refresh", token=admin)
    time.sleep(2)
    wait_until("the library scan", lambda: scan_finished(admin))

    folders = by_name(api("GET", "/Library/VirtualFolders", token=admin))
    viewer = api("POST", "/Users/New", {"Name": "viewer", "Password": viewer_password}, token=admin)
    viewer_id = viewer["Id"]
    policy = viewer["Policy"]
    policy["EnableAllFolders"] = False
    policy["EnabledFolders"] = [folders["Movies"]["ItemId"], folders["Music"]["ItemId"]]
    policy["MaxParentalRating"] = 13
    policy["BlockedTags"] = ["blocked"]
    policy["EnableContentDownloading"] = False
    api("POST", f"/Users/{viewer_id}/Policy", policy, token=admin)
    configuration = viewer["Configuration"]
    configuration["AudioLanguagePreference"] = "eng"
    configuration["SubtitleMode"] = "Always"
    configuration["OrderedViews"] = [folders["Music"]["ItemId"], folders["Movies"]["ItemId"]]
    api("POST", query("/Users/Configuration", userId=viewer_id), configuration, token=admin)
    viewer_token = api("POST", "/Users/AuthenticateByName",
                       {"Username": "viewer", "Pw": viewer_password})["AccessToken"]

    items = by_name(api("GET", query("/Items", userId=admin_id, recursive="true",
                                     fields="Path"), token=admin)["Items"])
    heat, sintel, bunny = items["Heat"], items["Sintel"], items["Big Buck Bunny"]
    show = items["Fixture Show"]
    episodes = api("GET", query("/Items", userId=admin_id, recursive="true",
                                includeItemTypes="Episode", sortBy="SortName"),
                   token=admin)["Items"]
    tracks = api("GET", query("/Items", userId=admin_id, recursive="true",
                              includeItemTypes="Audio", sortBy="SortName"),
                 token=admin)["Items"]

    # User data.
    api("POST", query(f"/UserPlayedItems/{heat['Id']}", userId=admin_id,
                      datePlayed="2026-01-02T03:04:05Z"), token=admin)
    api("POST", query(f"/UserFavoriteItems/{show['Id']}", userId=admin_id), token=admin)
    api("POST", query(f"/UserItems/{episodes[1]['Id']}/UserData", userId=admin_id),
        {"PlaybackPositionTicks": 12_345_678, "LastPlayedDate": "2026-01-03T00:00:00Z"},
        token=admin)
    api("POST", query(f"/UserItems/{episodes[0]['Id']}/UserData", userId=admin_id),
        {"Played": True, "PlayCount": 3},
        token=admin)
    api("POST", query(f"/UserFavoriteItems/{tracks[0]['Id']}", userId=viewer_id),
        token=viewer_token)
    # The development line lets only administrators write here, even
    # their own data (RequestHelpers.AssertCanUpdateUser, 2026-12).
    data_token = admin if UNSTABLE else viewer_token
    api("POST", query(f"/UserItems/{tracks[1]['Id']}/UserData", userId=viewer_id),
        {"Rating": 8.5, "Likes": True}, token=data_token)
    api("POST", query(f"/UserItems/{sintel['Id']}/UserData", userId=viewer_id),
        {"PlaybackPositionTicks": 5_000_000}, token=data_token)

    # Lists.
    api("POST", "/Playlists", {
        "Name": "Fixture Mix", "Ids": [tracks[2]["Id"], tracks[0]["Id"]],
        "UserId": admin_id, "MediaType": "Audio",
        "Users": [{"UserId": viewer_id, "CanEdit": False}], "IsPublic": False,
    }, token=admin)
    members = f"{heat['Id']},{bunny['Id']}"
    collection = api("POST", query("/Collections", name="Fixture Set", ids=members),
                     token=admin)
    if UNSTABLE:
        # The development line's first refresh of a new collection
        # empties it again (2026-12): add the members once more.
        time.sleep(2)
        api("POST", query(f"/Collections/{collection['Id']}/Items", ids=members), token=admin)

    # An edited, locked item and an uploaded image.
    full = api("GET", query(f"/Items/{bunny['Id']}", userId=admin_id), token=admin)
    full["Overview"] = "Edited in the fixture."
    full["Genres"] = ["Animation", "Comedy", "Fixture"]
    full["Tags"] = ["edited"]
    full["LockedFields"] = ["Overview", "Genres"]
    full["ProviderIds"] = {**full.get("ProviderIds", {}), "Imdb": "tt1254207"}
    api("POST", f"/Items/{bunny['Id']}", full, token=admin)
    poster = base64.b64encode(png(64, 96, (200, 40, 40)))
    api("POST", f"/Items/{show['Id']}/Images/Primary", raw=poster,
        content_type="image/png", token=admin)
    profile = base64.b64encode(png(32, 32, (40, 40, 200)))
    api("POST", query("/UserImage", userId=viewer_id), raw=profile,
        content_type="image/png", token=admin)

    # An API key and display preferences.
    api("POST", query("/Auth/Keys", app="fixture-app"), token=admin)
    api("POST", query("/DisplayPreferences/usersettings", userId=admin_id, client="emby"), {
        "Id": "usersettings", "SortBy": "SortName", "SortOrder": "Ascending",
        "RememberIndexing": False, "RememberSorting": True, "PrimaryImageHeight": 250,
        "PrimaryImageWidth": 250, "ScrollDirection": "Horizontal", "ShowBackdrop": True,
        "ShowSidebar": False, "Client": "emby",
        "CustomPrefs": {"homesection0": "resume", "homesection1": "smalllibrarytiles",
                        "chromecastVersion": "stable", "skipForwardLength": "30000"},
    }, token=admin)
    return {"admin": (admin, admin_id), "viewer": (viewer_token, viewer_id)}


def record(tokens, answers):
    """What the API answers each user, for later comparison."""
    os.makedirs(answers, exist_ok=True)
    fields = ",".join([
        "Path", "ProviderIds", "Genres", "Studios", "Tags", "People", "Overview",
        "DateCreated", "SortName", "ParentId", "MediaSources", "MediaStreams",
        "Chapters", "LockedFields", "OfficialRating", "ProductionLocations",
    ])
    for name, (token, user_id) in tokens.items():
        answer = {
            "user": api("GET", f"/Users/{user_id}", token=token),
            "views": api("GET", query("/UserViews", userId=user_id), token=token),
            "items": api("GET", query("/Items", userId=user_id, recursive="true",
                                      fields=fields, sortBy="SortName"), token=token),
            "resume": api("GET", query("/UserItems/Resume", userId=user_id), token=token),
            "playlists": api("GET", query("/Items", userId=user_id, recursive="true",
                                          includeItemTypes="Playlist"), token=token),
        }
        with open(os.path.join(answers, f"{name}.json"), "w", encoding="utf-8") as file:
            json.dump(answer, file, indent=1, sort_keys=True)
            file.write("\n")


def main():
    if os.path.exists(OUT):
        shutil.rmtree(OUT)
    media = os.path.join(OUT, "media")
    make_media(media)
    work = tempfile.mkdtemp(prefix="foxden-fixture-")
    config = os.path.join(work, "config")
    cache = os.path.join(work, "cache")
    os.makedirs(config)
    os.makedirs(cache)
    uid, gid = os.getuid(), os.getgid()
    podman(
        "run", "-d", "--name", CONTAINER, "--network", "none",
        "--userns", "keep-id", "--user", f"{uid}:{gid}",
        "-e", "TZ=UTC",
        "-v", f"{config}:/config", "-v", f"{cache}:/cache", "-v", f"{media}:/media:ro",
        IMAGE,
    )
    try:
        wait_until("the server", healthy)
        version = api("GET", "/System/Info/Public")["Version"]
        if VERSION is not None and version != VERSION:
            sys.exit(f"the image runs Jellyfin {version}, not {VERSION}")
        print(f"Jellyfin {version}")
        tokens = setup("admin-password", "viewer-password")
        record(tokens, os.path.join(OUT, "answers"))
    except SystemExit:
        sys.stderr.write(podman("logs", CONTAINER, check=False).decode(errors="replace")[-4000:])
        raise
    finally:
        podman("stop", "-t", "30", CONTAINER, check=False)
        podman("rm", "-f", CONTAINER, check=False)
    shutil.copytree(config, os.path.join(OUT, "program-data"),
                    ignore=shutil.ignore_patterns("log"))
    shutil.rmtree(work)
    print(f"wrote {OUT}")


if __name__ == "__main__":
    main()
