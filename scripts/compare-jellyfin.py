#!/usr/bin/env python3
"""Measures Foxden against Jellyfin 10.11.11 on the same media and requests.

Both servers get the same media folders, the same setup through the API
(the startup wizard, an administrator, libraries with the same options,
user data marked through the API) and the same requests, one server at a
time on an otherwise idle machine:
- startup: until `/System/Info/Public` answers, and resident memory then;
- the first scan of a synthetic library (`measure-large-library.py`'s
  tree with NFOs, `--scale`, its videos made one tiny valid MKV, hard
  linked, and its tracks tiny tagged FLACs, so both probe them as real
  media), its time, CPU and the peak memory; an unchanged rescan;
- the median and 95th percentile of the API requests jellyfin-web makes
  (`--runs` each), and of the five a home screen makes together;
- a library of real videos made with ffmpeg (`--clips` 1080p H.264 + AAC
  episodes of 60 s): its scan (probing), trickplay generation,
  PlaybackInfo, a direct stream read whole, and an HLS transcode to
  720p H.264 at 3 Mbit/s with every segment fetched as fast as given
  (time to the first segment, to the last, and CPU per second of video);
- resident memory when idle at the end, 15 s and a minute after the
  last request.

Jellyfin runs in Podman (docker.io/jellyfin/jellyfin:10.11.11) without a
network: its requests run in the container's network namespace
(`podman unshare nsenter`), so no metadata is fetched from the internet;
both servers' libraries also have every internet fetcher switched off.
Foxden runs from `FOXDEN_BIN` in a systemd user scope, so CPU is read the
same way for both: the cgroup's `cpu.stat` (the server and its ffmpeg).
Foxden's CPU is also given with PostgreSQL's (the `jf-postgres`
container's cgroup), since Jellyfin's SQLite runs in its own process.
Foxden transcodes with ffmpeg (its GPU path hidden) unless `--gpu`.

Writes <work>/<server>.json and prints a Markdown report (also
<work>/report.md) from whichever of them exist.

Usage:
  scripts/compare-jellyfin.py --work DIR [--scale 0.1] [--runs 10]
      [--clips 24] [--servers foxden,jellyfin] [--gpu]
Environment:
  DATABASE_URL         a PostgreSQL role that may create databases (the
                       script makes and drops foxden_compare)
  JELLYFIN_FFMPEG_DIR  jellyfin-ffmpeg, for making the clips and Foxden's
                       transcodes
  FOXDEN_BIN           the server binary (default target/release/foxden)
"""

import argparse
import importlib.util
import json
import os
import statistics
import subprocess
import sys
import time
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
IMAGE = "docker.io/jellyfin/jellyfin:10.11.11"
CONTAINER = "foxden-compare-jellyfin"
DATABASE = "foxden_compare"
FOXDEN_PORT = 38099
JELLYFIN_PORT = 8096
AUTH = 'MediaBrowser Client="compare", Device="compare", DeviceId="compare-harness", Version="1"'
TICKS = 10_000_000
CLIP_SECONDS = 60


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), HERE / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


LARGE = load("measure-large-library")
RESOURCES = load("measure-resources")


# --- media --------------------------------------------------------------------

def make_clips(real, count, ffmpeg):
    """`count` episodes of 60 s, 1080p H.264 High at 5 Mbit/s with stereo
    AAC, in two series with posters; made once."""
    marker = real / ".clips"
    if marker.exists() and marker.read_text() == str(count):
        return
    subprocess.run(["rm", "-rf", str(real)], check=True)
    first = real / "first.mkv"
    first.parent.mkdir(parents=True)
    subprocess.run([ffmpeg, "-v", "error", "-f", "lavfi", "-i",
                    f"testsrc2=size=1920x1080:rate=24000/1001:duration={CLIP_SECONDS}",
                    "-f", "lavfi", "-i", f"sine=frequency=440:sample_rate=48000:duration={CLIP_SECONDS}",
                    "-ac", "2", "-c:v", "libx264", "-preset", "veryfast", "-profile:v", "high",
                    "-b:v", "5M", "-maxrate", "6M", "-bufsize", "10M", "-g", "48",
                    "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", str(first)],
                   check=True)
    for number in range(count):
        series = f"Clip Show {number % 2 + 1} (2020)"
        folder = real / "shows" / series / "Season 01"
        folder.mkdir(parents=True, exist_ok=True)
        episode = number // 2 + 1
        target = folder / f"Clip Show {number % 2 + 1} - S01E{episode:02d} - Episode {episode}.mkv"
        # The same picture, a different file: each is probed on its own.
        subprocess.run([ffmpeg, "-v", "error", "-i", str(first), "-c", "copy",
                        "-metadata", f"title=Episode {episode}", str(target)], check=True)
        poster = real / "shows" / series / "poster.jpg"
        if not poster.exists():
            subprocess.run([ffmpeg, "-v", "error", "-f", "lavfi", "-i",
                            "testsrc2=size=1000x1500:duration=1", "-frames:v", "1",
                            "-q:v", "3", str(poster)], check=True)
    first.unlink()
    marker.write_text(str(count))


def tag_music(music, ffmpeg):
    """Makes the synthetic tree's tracks tiny real FLACs tagged with their
    artist, album, title and number (Jellyfin takes artists from tags
    only); made once."""
    marker = music / ".tagged"
    if marker.exists():
        return
    template = music.parent / "template.flac"
    subprocess.run([ffmpeg, "-v", "error", "-y", "-f", "lavfi", "-i",
                    "anullsrc=r=44100:cl=stereo", "-t", "0.2", "-c:a", "flac", str(template)],
                   check=True)
    tracks = sorted(music.glob("*/*/*.flac"))

    def tag(track):
        album = track.parent.name
        artist = track.parent.parent.name
        year = album.rsplit("(", 1)[1].rstrip(")")
        number = int(track.name.split(" ", 1)[0])
        made = track.with_suffix(".tmp.flac")
        subprocess.run([ffmpeg, "-v", "error", "-y", "-i", str(template), "-c", "copy",
                        "-metadata", f"artist={artist}", "-metadata", f"album_artist={artist}",
                        "-metadata", f"album={album.rsplit(' (', 1)[0]}", "-metadata", f"date={year}",
                        "-metadata", f"title=Track {number}", "-metadata", f"track={number}",
                        "-metadata", "genre=Electronic", str(made)], check=True)
        made.replace(track)

    with ThreadPoolExecutor(os.cpu_count()) as pool:
        list(pool.map(tag, tracks))
    template.unlink()
    marker.write_text("")


def real_videos(media, ffmpeg):
    """Makes the synthetic tree's videos one tiny valid MKV (1 s, 64x64
    H.264 with AAC), hard links of one file: both servers then probe
    each once, as real media, instead of failing on it at every scan;
    made once."""
    marker = media / ".videos"
    if marker.exists():
        return
    template = media / "template.mkv"
    subprocess.run([ffmpeg, "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=64x64:rate=24:duration=1",
                    "-f", "lavfi", "-i", "sine=duration=1", "-c:v", "libx264", "-preset", "ultrafast",
                    "-c:a", "aac", "-shortest", str(template)], check=True)
    for folder in ["movies", "shows"]:
        for video in (media / folder).rglob("*.mkv"):
            video.unlink()
            os.link(template, video)
    template.unlink()
    marker.write_text("")


# --- measuring (runs where the server answers) ----------------------------------

class Client:
    def __init__(self, base):
        self.base = base
        self.token = None

    def open(self, method, path, body=None):
        headers = {"Authorization": AUTH}
        if self.token:
            headers["X-Emby-Token"] = self.token
        data = None
        if body is not None:
            data = json.dumps(body).encode()
            headers["Content-Type"] = "application/json"
        url = path if path.startswith("http") else self.base + path
        request = urllib.request.Request(url, data=data, method=method, headers=headers)
        return urllib.request.urlopen(request, timeout=1800)

    def call(self, method, path, body=None):
        with self.open(method, path, body) as response:
            return response.read()

    def json(self, path, body=None):
        return json.loads(self.call("POST" if body is not None else "GET", path, body))


def cgroup_cpu(cgroup):
    """The cgroup's CPU seconds so far (user and system)."""
    for line in (Path("/sys/fs/cgroup") / cgroup.lstrip("/") / "cpu.stat").read_text().splitlines():
        if line.startswith("usage_usec "):
            return int(line.split()[1]) / 1e6
    return 0.0


def status_mib(pid, field):
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith(field + ":"):
            return int(line.split()[1]) / 1024
    return 0.0


class Meter:
    """CPU of the server's cgroup (and PostgreSQL's), memory of its process."""

    def __init__(self, pid, cgroup, database_cgroup):
        self.pid = pid
        self.cgroup = cgroup
        self.database_cgroup = database_cgroup

    def cpu(self):
        database = cgroup_cpu(self.database_cgroup) if self.database_cgroup else 0.0
        return cgroup_cpu(self.cgroup), database

    def rss(self):
        return status_mib(self.pid, "VmRSS")

    def peak(self):
        return status_mib(self.pid, "VmHWM")


class Span:
    """Wall time and CPU of a part of the run."""

    def __init__(self, meter):
        self.meter = meter

    def __enter__(self):
        self.wall = time.perf_counter()
        self.cpu = self.meter.cpu()
        return self

    def __exit__(self, *_):
        self.seconds = time.perf_counter() - self.wall
        server, database = self.meter.cpu()
        self.server_cpu = server - self.cpu[0]
        self.database_cpu = database - self.cpu[1]

    def result(self, **extra):
        return {"seconds": round(self.seconds, 2), "server_cpu": round(self.server_cpu, 2),
                "database_cpu": round(self.database_cpu, 2), **extra}


def wait_for_tasks(client, keys, started):
    """Waits until the tasks `keys` have each ended after `started` and
    every task is idle."""
    while True:
        time.sleep(0.5)
        tasks = client.json("/ScheduledTasks")
        done = True
        for task in tasks:
            if task["State"] != "Idle":
                done = False
            if task.get("Key") in keys:
                result = task.get("LastExecutionResult") or {}
                ended = result.get("EndTimeUtc")
                if not ended or LARGE.parse_time(ended) < started:
                    done = False
        if done:
            return


def run_task(client, key):
    """Runs the task and waits until every task is idle (work the task
    queued, such as Foxden's intro detection after a scan, included): the
    task's own seconds."""
    task = next(task for task in client.json("/ScheduledTasks") if task.get("Key") == key)
    started = time.time() - 1
    client.call("POST", f"/ScheduledTasks/Running/{task['Id']}")
    wait_for_tasks(client, {key}, started)
    task = next(task for task in client.json("/ScheduledTasks") if task.get("Key") == key)
    result = task["LastExecutionResult"]
    return round(LARGE.parse_time(result["EndTimeUtc"]) - LARGE.parse_time(result["StartTimeUtc"]), 2)


def timed(client, runs, path):
    client.call("GET", path)
    times = []
    size = 0
    for _ in range(runs):
        start = time.perf_counter()
        size = len(client.call("GET", path))
        times.append((time.perf_counter() - start) * 1000)
    times.sort()
    p95 = times[min(len(times) - 1, int(round(0.95 * (len(times) - 1))))]
    return {"median": round(statistics.median(times), 1), "p95": round(p95, 1), "bytes": size}


def library_options():
    """No pictures from the videos, nothing from the internet, no files
    written next to the media: the same for both servers."""
    kinds = ["Movie", "Series", "Season", "Episode", "MusicAlbum", "MusicArtist", "Audio",
             "Video", "BoxSet", "Person"]
    return {"LibraryOptions": {
        "SaveLocalMetadata": False, "EnableRealtimeMonitor": False,
        "EnableChapterImageExtraction": False, "ExtractChapterImagesDuringLibraryScan": False,
        "EnableTrickplayImageExtraction": False, "ExtractTrickplayImagesDuringLibraryScan": False,
        "SaveTrickplayWithMedia": False, "EnableEmbeddedTitles": False,
        "DisabledSubtitleFetchers": ["Open Subtitles"], "SubtitleDownloadLanguages": [],
        "DownloadImagesInAdvance": False, "EnableLUFSScan": False, "EnableAutomaticSeriesGrouping": False,
        "TypeOptions": [{"Type": kind, "MetadataFetchers": [], "ImageFetchers": [],
                         "MetadataFetcherOrder": [], "ImageFetcherOrder": []} for kind in kinds],
    }}


def add_library(client, name, kind, path, options):
    query = urllib.parse.urlencode({"name": name, "collectionType": kind,
                                    "paths": str(path), "refreshLibrary": "false"})
    client.call("POST", f"/Library/VirtualFolders?{query}", options)


def set_up(client):
    for _ in range(600):
        try:
            client.call("GET", "/Startup/Configuration")
            break
        except OSError:
            time.sleep(0.5)
    client.call("POST", "/Startup/Configuration", {"UICulture": "en-US", "MetadataCountryCode": "US",
                                                  "PreferredMetadataLanguage": "en"})
    client.call("GET", "/Startup/User")
    client.call("POST", "/Startup/User", {"Name": "admin", "Password": "pw"})
    client.call("POST", "/Startup/Complete")
    login = client.json("/Users/AuthenticateByName", {"Username": "admin", "Pw": "pw"})
    client.token = login["AccessToken"]
    return login["User"]["Id"]


def items(client, query):
    return client.json(f"/Items?Recursive=true&SortBy=SortName,Id&{query}")["Items"]


def mark_user_data(client, user, views):
    """The same marks on both, through the API: a fifth of the movies and
    tracks played, 2% of the movies half watched, 5% favourite, and the
    first episodes of 30% of the series."""
    calls = []
    movies = items(client, f"ParentId={views['movies']}&IncludeItemTypes=Movie")
    tracks = items(client, f"ParentId={views['music']}&IncludeItemTypes=Audio")
    for number, item in enumerate(movies + tracks):
        if number % 5 == 0:
            calls.append(("POST", f"/UserPlayedItems/{item['Id']}?userId={user}", None))
        if number % 50 == 1 and item["Type"] == "Movie":
            calls.append(("POST", f"/UserItems/{item['Id']}/UserData?userId={user}",
                          {"PlaybackPositionTicks": 600 * TICKS, "LastPlayedDate": "2026-01-01T00:00:00Z"}))
        if number % 20 == 2:
            calls.append(("POST", f"/UserFavoriteItems/{item['Id']}?userId={user}", None))
    for number, series in enumerate(items(client, f"ParentId={views['tvshows']}&IncludeItemTypes=Series")):
        if number % 10 >= 3:
            continue
        episodes = client.json(f"/Shows/{series['Id']}/Episodes?userId={user}&Limit={5 + number % 15}")
        for episode in episodes["Items"]:
            if episode.get("ParentIndexNumber") == 1:
                calls.append(("POST", f"/UserPlayedItems/{episode['Id']}?userId={user}", None))

    def send(call):
        client.call(*call)

    with ThreadPoolExecutor(8) as pool:
        list(pool.map(send, calls))
    return len(calls)


def views_of(client):
    """The synthetic libraries' views, by the keys `measure-large-library` uses."""
    names = {"movies": "movies", "shows": "tvshows", "music": "music"}
    return {names[view["Name"]]: view["Id"] for view in client.json("/UserViews")["Items"]
            if view["Name"] in names}


def measure_large(client, meter, user, media, sizes, runs, server):
    options = library_options()
    for name, kind in [("movies", "movies"), ("shows", "tvshows"), ("music", "music")]:
        add_library(client, name, kind, media / name, options)
    with Span(meter) as scan:
        task = run_task(client, "RefreshLibrary")
    result = {"first_scan": scan.result(peak_rss=round(meter.peak()), task=task)}
    views = views_of(client)
    counts = {}
    for kind in ["Movie", "Series", "Season", "Episode", "MusicAlbum", "MusicArtist", "Audio"]:
        counts[kind] = client.json(f"/Items?Recursive=true&IncludeItemTypes={kind}&Limit=0")["TotalRecordCount"]
    result["counts"] = counts
    print(f"  counted: {counts}", file=sys.stderr)
    with Span(meter) as marking:
        result["user_data_calls"] = mark_user_data(client, user, views)
    result["user_data"] = marking.result()
    if server == "foxden":
        result["statistics_wait"] = wait_for_statistics()
    api, _ = LARGE.requests(client, views, user, sizes)
    with Span(meter) as requests:
        result["requests"] = {name: timed(client, runs, path) for name, path in api}
    result["requests_cpu"] = requests.result()
    fields = "Fields=PrimaryImageAspectRatio,MediaSourceCount,BasicSyncInfo&ImageTypeLimit=1&EnableImageTypes=Primary,Backdrop,Thumb"
    home = [
        "/UserViews",
        f"/UserItems/Resume?Limit=12&MediaTypes=Video&{fields}&EnableTotalRecordCount=false",
        f"/Shows/NextUp?Limit=24&{fields}&EnableTotalRecordCount=false&DisableFirstEpisode=false",
        f"/Items/Latest?ParentId={views['movies']}&Limit=16&{fields}",
        f"/Items/Latest?ParentId={views['tvshows']}&Limit=16&{fields}",
    ]
    result["home_together"] = together(client, runs, home)
    with Span(meter) as rescan:
        task = run_task(client, "RefreshLibrary")
    result["rescan"] = rescan.result(peak_rss=round(meter.peak()), task=task)
    return result


def wait_for_statistics():
    """Waits (at most two minutes) until PostgreSQL's autovacuum has
    analyzed the user data just written, as it has on any server in use:
    until then the planner takes the table for nearly empty, and the
    unplayed movies took 170 ms instead of 23. The seconds waited."""
    started = time.perf_counter()
    while time.perf_counter() - started < 120:
        changed = LARGE.psql(
            "SELECT coalesce(max(n_mod_since_analyze), 0) FROM pg_stat_user_tables WHERE relname = 'user_data'",
            DATABASE,
        )
        if int(changed or 0) < 100:
            break
        time.sleep(2)
    return round(time.perf_counter() - started, 1)


def together(client, runs, paths):
    """The median and p95 of `paths` fetched at once, as a page does."""
    times = []
    with ThreadPoolExecutor(len(paths)) as pool:
        list(pool.map(lambda path: client.call("GET", path), paths))
        for _ in range(runs):
            start = time.perf_counter()
            list(pool.map(lambda path: client.call("GET", path), paths))
            times.append((time.perf_counter() - start) * 1000)
    times.sort()
    p95 = times[min(len(times) - 1, int(round(0.95 * (len(times) - 1))))]
    return {"median": round(statistics.median(times), 1), "p95": round(p95, 1)}


def measure_real(client, meter, user, real, runs):
    add_library(client, "clips", "tvshows", real / "shows", library_options())
    with Span(meter) as scan:
        task = run_task(client, "RefreshLibrary")
    result = {"scan": scan.result(task=task)}
    view = next(view["Id"] for view in client.json("/UserViews")["Items"] if view["Name"] == "clips")
    clips = items(client, f"ParentId={view}&IncludeItemTypes=Episode")
    result["clips"] = len(clips)
    # Trickplay: switched on for the library, then the scheduled task.
    folder = next(folder for folder in client.json("/Library/VirtualFolders") if folder["Name"] == "clips")
    options = folder["LibraryOptions"]
    options["EnableTrickplayImageExtraction"] = True
    client.call("POST", "/Library/VirtualFolders/LibraryOptions", {"Id": folder["ItemId"], "LibraryOptions": options})
    with Span(meter) as trickplay:
        task = run_task(client, "RefreshTrickplayImages")
    result["trickplay"] = trickplay.result(task=task)
    clip = clips[len(clips) // 2]
    series = clip["SeriesId"]
    result["poster"] = timed(client, runs, f"/Items/{series}/Images/Primary?fillWidth=300&fillHeight=450&quality=96&tag=a")
    result["playback_info"] = timed_post(client, runs, f"/Items/{clip['Id']}/PlaybackInfo?userId={user}",
                                         playback_body(RESOURCES.DIRECT_PROFILE, direct=True))
    with Span(meter) as direct:
        query = urllib.parse.urlencode({"static": "true", "mediaSourceId": clip["Id"]})
        size = len(client.call("GET", f"/Videos/{clip['Id']}/stream?{query}"))
    result["direct_stream"] = direct.result(bytes=size)
    result["direct_stream"]["seconds"] = max(direct.seconds, 1e-6)
    result["transcode"] = transcode(client, meter, user, clips[0])
    result["transcode_again"] = transcode(client, meter, user, clips[1])
    return result


def playback_body(profile, direct):
    return {"DeviceProfile": profile, "MaxStreamingBitrate": profile["MaxStreamingBitrate"],
            "StartTimeTicks": 0, "IsPlayback": True, "AutoOpenLiveStream": True,
            "EnableDirectPlay": direct, "EnableDirectStream": direct, "EnableTranscoding": True,
            "AllowVideoStreamCopy": direct, "AllowAudioStreamCopy": True}


def timed_post(client, runs, path, body):
    client.call("POST", path, body)
    times = []
    for _ in range(runs):
        start = time.perf_counter()
        client.call("POST", path, body)
        times.append((time.perf_counter() - start) * 1000)
    times.sort()
    return {"median": round(statistics.median(times), 1), "p95": round(times[-1], 1)}


def transcode(client, meter, user, clip):
    """An HLS transcode to 720p at 3 Mbit/s, every segment fetched in turn
    as soon as the last came."""
    with Span(meter) as span:
        start = time.perf_counter()
        info = client.json(f"/Items/{clip['Id']}/PlaybackInfo?userId={user}",
                           playback_body(RESOURCES.TRANSCODE_PROFILE, direct=False))
        source = info["MediaSources"][0]
        master_path = source["TranscodingUrl"]
        master_url = client.base + master_path
        master = client.call("GET", master_path).decode()
        variant = next(line for line in master.splitlines() if line and not line.startswith("#"))
        variant_url = urllib.parse.urljoin(master_url, variant)
        playlist = client.call("GET", variant_url).decode()
        segments = [urllib.parse.urljoin(variant_url, line) for line in playlist.splitlines()
                    if line and not line.startswith("#")]
        first = None
        size = 0
        for url in segments:
            size += len(client.call("GET", url))
            if first is None:
                first = time.perf_counter() - start
        query = urllib.parse.urlencode({"deviceId": "compare-harness", "playSessionId": info["PlaySessionId"]})
        client.call("DELETE", f"/Videos/ActiveEncodings?{query}")
    seconds = CLIP_SECONDS
    return span.result(first_segment=round(first, 2), segments=len(segments), bytes=size,
                       cpu_per_video_second=round(span.server_cpu / seconds, 3),
                       speed=round(seconds / span.seconds, 1))


def measure(args):
    """Runs every measurement against `args.base`; writes the JSON."""
    work = args.work
    meter = Meter(args.pid, args.cgroup, args.database_cgroup)
    client = Client(args.base)
    started = time.perf_counter()
    # Jellyfin answers with a setup server while it starts (503s); ready
    # is `/health` healthy and the public info answering.
    while True:
        try:
            if client.call("GET", "/health").strip() == b"Healthy":
                client.call("GET", "/System/Info/Public")
                break
        except OSError:
            pass
        if time.perf_counter() - started > 300:
            sys.exit("the server did not start")
        time.sleep(0.05)
    result = {"startup_seconds": round(time.perf_counter() - started + args.started_offset, 2)}
    time.sleep(3)
    result["idle_rss_start"] = round(meter.rss())
    info = client.json("/System/Info/Public")
    result["version"] = f"{info.get('ProductName')} {info.get('Version')}"
    if args.server == "foxden":
        # Foxden reports the Jellyfin version it speaks; its own comes
        # from the binary, with the commit it was built at.
        binary = os.environ.get("FOXDEN_BIN", "target/release/foxden")
        own = subprocess.run([binary, "--version"], capture_output=True, text=True, check=True)
        commit = subprocess.run(["git", "rev-parse", "--short", "HEAD"], capture_output=True, text=True)
        result["version"] = f"{own.stdout.strip()} {commit.stdout.strip()}".strip()
    user = set_up(client)
    sizes = LARGE.Sizes(args.scale)
    # The clips first, alone: their scan is then theirs only.
    result["real"] = measure_real(client, meter, user, work / "real", args.runs)
    result["large"] = measure_large(client, meter, user, work / "media", sizes, args.runs, args.server)
    time.sleep(15)
    result["idle_rss_end"] = round(meter.rss())
    time.sleep(45)
    result["idle_rss_late"] = round(meter.rss())
    result["peak_rss"] = round(meter.peak())
    (work / f"{args.server}.json").write_text(json.dumps(result, indent=1))


# --- servers ------------------------------------------------------------------

def cgroup_of(pid):
    for line in Path(f"/proc/{pid}/cgroup").read_text().splitlines():
        if line.startswith("0::"):
            return line[3:]
    sys.exit(f"no cgroup v2 for {pid}")


def container_pid(name):
    return int(subprocess.run(["podman", "inspect", "-f", "{{.State.Pid}}", name],
                              capture_output=True, text=True, check=True).stdout)


def measure_command(args, server, base, pid, cgroup, database_cgroup, offset):
    command = [sys.executable, "-I", str(Path(__file__).resolve()), "measure",
               "--server", server, "--work", str(args.work), "--base", base, "--pid", str(pid),
               "--cgroup", cgroup, "--scale", str(args.scale), "--runs", str(args.runs),
               "--started-offset", str(offset)]
    if database_cgroup:
        command += ["--database-cgroup", database_cgroup]
    return command


def run_foxden(args):
    psql = LARGE.psql
    psql(f"DROP DATABASE IF EXISTS {DATABASE}", "postgres")
    psql(f"CREATE DATABASE {DATABASE}", "postgres")
    data = args.work / "foxden-data"
    subprocess.run(["rm", "-rf", str(data)], check=True)
    url = urllib.parse.urlparse(os.environ["DATABASE_URL"])._replace(path=f"/{DATABASE}")
    binary = os.environ.get("FOXDEN_BIN", "target/release/foxden")
    ffmpeg = Path(os.environ["JELLYFIN_FFMPEG_DIR"]) / "ffmpeg"
    environment = dict(os.environ)
    if not args.gpu:
        environment["VK_DRIVER_FILES"] = "/nonexistent.json"
        environment["VK_ICD_FILENAMES"] = "/nonexistent.json"
    log = open(args.work / "foxden.log", "w")
    unit = f"foxden-compare-{os.getpid()}"
    server = subprocess.Popen(
        ["systemd-run", "--user", "--scope", "--quiet", f"--unit={unit}", "--",
         binary, "--database-url", urllib.parse.urlunparse(url), "--datadir", str(data),
         "--bind", f"127.0.0.1:{FOXDEN_PORT}", "--webdir", "crates/foxden-web/site",
         "--ffmpeg", str(ffmpeg)],
        stdout=log, stderr=subprocess.STDOUT, env=environment)
    started = time.perf_counter()
    try:
        cgroup = None
        while cgroup is None or "foxden-compare" not in cgroup:
            time.sleep(0.02)
            cgroup = cgroup_of(server.pid)
        database = cgroup_of(container_pid("jf-postgres"))
        offset = time.perf_counter() - started
        subprocess.run(measure_command(args, "foxden", f"http://127.0.0.1:{FOXDEN_PORT}",
                                       server.pid, cgroup, database, offset), check=True)
    finally:
        server.terminate()
        server.wait()
        log.close()
    psql(f"DROP DATABASE IF EXISTS {DATABASE}", "postgres")


def run_jellyfin(args):
    home = args.work / "jellyfin"
    subprocess.run(["podman", "rm", "-f", CONTAINER], capture_output=True, check=False)
    subprocess.run(["podman", "unshare", "rm", "-rf", str(home)], check=True)
    (home / "config").mkdir(parents=True)
    (home / "cache").mkdir()
    started = time.perf_counter()
    media = args.work / "media"
    real = args.work / "real"
    subprocess.run(["podman", "run", "-d", "--name", CONTAINER, "--network", "none",
                    "-v", f"{home / 'config'}:/config", "-v", f"{home / 'cache'}:/cache",
                    "-v", f"{media}:{media}:ro", "-v", f"{real}:{real}:ro", IMAGE],
                   check=True, capture_output=True)
    try:
        pid = container_pid(CONTAINER)
        offset = time.perf_counter() - started
        cgroup = cgroup_of(pid)
        subprocess.run(["podman", "unshare", "nsenter", f"--net=/proc/{pid}/ns/net", "--"]
                       + measure_command(args, "jellyfin", f"http://127.0.0.1:{JELLYFIN_PORT}",
                                         pid, cgroup, None, offset), check=True)
    finally:
        logs = subprocess.run(["podman", "logs", CONTAINER], capture_output=True, text=True, check=False)
        (args.work / "jellyfin.log").write_text(logs.stdout + logs.stderr)
        if not args.keep:
            subprocess.run(["podman", "stop", "-t", "30", CONTAINER], capture_output=True, check=False)
            subprocess.run(["podman", "rm", "-f", CONTAINER], capture_output=True, check=False)


# --- report -------------------------------------------------------------------

def report(work):
    results = {}
    for server in ["foxden", "jellyfin"]:
        path = work / f"{server}.json"
        if path.exists():
            results[server] = json.loads(path.read_text())
    if not results:
        sys.exit("nothing measured")
    names = list(results)
    labels = {"foxden": "Foxden", "jellyfin": "Jellyfin"}
    title = " | ".join(f"{labels[name]} {results[name]['version'].removeprefix('foxden ').removeprefix('Jellyfin Server ')}" for name in names)

    def row(label, value):
        cells = []
        for name in names:
            try:
                cells.append(value(results[name]))
            except (KeyError, TypeError):
                cells.append("")
        return f"| {label} | " + " | ".join(cells) + " |"

    def span(part, key="seconds"):
        return lambda result: f"{part(result)[key]:.1f}"

    def with_database(part):
        def cell(result):
            value = part(result)
            if value.get("database_cpu"):
                return f"{value['server_cpu']:.1f} (+{value['database_cpu']:.1f} PostgreSQL)"
            return f"{value['server_cpu']:.1f}"
        return cell

    large = lambda result: result["large"]
    real = lambda result: result["real"]
    lines = [f"| Measure | {title} |", "|---|" + "---:|" * len(names)]
    lines += [
        row("startup, s", lambda r: f"{r['startup_seconds']:.2f}"),
        row("idle memory after start, MiB", lambda r: str(r["idle_rss_start"])),
        row("first scan: the scan task, s", span(lambda r: large(r)["first_scan"], "task")),
        row("first scan: until all work it queued is done, s", span(lambda r: large(r)["first_scan"])),
        row("first scan: CPU s until then", with_database(lambda r: large(r)["first_scan"])),
        row("peak memory after the first scan, MiB", lambda r: str(large(r)["first_scan"]["peak_rss"])),
        row("unchanged rescan, s", span(lambda r: large(r)["rescan"])),
        row("unchanged rescan, CPU s", with_database(lambda r: large(r)["rescan"])),
        row("user data marks through the API, s", span(lambda r: large(r)["user_data"])),
        row("home screen's five requests at once, median ms",
            lambda r: f"{large(r)['home_together']['median']:.1f}"),
        row("the timed requests, CPU s", with_database(lambda r: large(r)["requests_cpu"])),
        row("real clips: scan task, s", span(lambda r: real(r)["scan"], "task")),
        row("real clips: until all work it queued is done, s", span(lambda r: real(r)["scan"])),
        row("real clips: CPU s until then", with_database(lambda r: real(r)["scan"])),
        row("real clips: trickplay, s", span(lambda r: real(r)["trickplay"])),
        row("real clips: trickplay, CPU s", with_database(lambda r: real(r)["trickplay"])),
        row("poster resized to 300x450, median ms", lambda r: f"{real(r)['poster']['median']:.1f}"),
        row("PlaybackInfo, median ms", lambda r: f"{real(r)['playback_info']['median']:.1f}"),
        row("direct stream of a 60 s clip, MB/s",
            lambda r: f"{real(r)['direct_stream']['bytes'] / real(r)['direct_stream']['seconds'] / 1e6:.0f}"),
        row("transcode: first segment, s", lambda r: f"{real(r)['transcode']['first_segment']:.2f}"),
        row("transcode: all of 60 s, s", span(lambda r: real(r)["transcode"])),
        row("transcode: CPU per second of video", lambda r: f"{real(r)['transcode']['cpu_per_video_second']:.2f}"),
        row("transcode again: first segment, s", lambda r: f"{real(r)['transcode_again']['first_segment']:.2f}"),
        row("idle memory at the end, MiB", lambda r: str(r["idle_rss_end"])),
        row("idle memory a minute later, MiB", lambda r: str(r.get("idle_rss_late", "—"))),
        row("peak memory, MiB", lambda r: str(r["peak_rss"])),
    ]
    counts = next(iter(results.values()))["large"]["counts"]
    head = ["Library: " + ", ".join(f"{count} {kind}" for kind, count in counts.items()) + ".", ""]
    for name in names:
        if results[name]["large"]["counts"] != counts:
            head.append(f"{name} counted differently: {results[name]['large']['counts']}.")
    requests = ["", f"| API request, median ms (p95) | {title} |", "|---|" + "---:|" * len(names)]
    first = next(iter(results.values()))
    for request in first["large"]["requests"]:
        cells = []
        for name in names:
            timing = results[name]["large"]["requests"].get(request)
            cells.append(f"{timing['median']:.1f} ({timing['p95']:.1f})" if timing else "")
        requests.append(f"| {request} | " + " | ".join(cells) + " |")
    text = "\n".join(head + lines + requests) + "\n"
    (work / "report.md").write_text(text)
    print(text)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("action", nargs="?", default="run", choices=["run", "measure", "report"])
    parser.add_argument("--work", required=True, type=Path)
    parser.add_argument("--scale", type=float, default=0.1)
    parser.add_argument("--runs", type=int, default=10)
    parser.add_argument("--clips", type=int, default=24)
    parser.add_argument("--servers", default="foxden,jellyfin")
    parser.add_argument("--gpu", action="store_true", help="let Foxden transcode on the GPU")
    parser.add_argument("--keep", action="store_true", help="leave Jellyfin's container running")
    # Set by `run` for `measure`.
    parser.add_argument("--server")
    parser.add_argument("--base")
    parser.add_argument("--pid", type=int)
    parser.add_argument("--cgroup")
    parser.add_argument("--database-cgroup")
    parser.add_argument("--started-offset", type=float, default=0.0)
    args = parser.parse_args()
    args.work = args.work.resolve()
    if args.action == "measure":
        measure(args)
        return
    if args.action == "run":
        args.work.mkdir(parents=True, exist_ok=True)
        ffmpeg = str(Path(os.environ["JELLYFIN_FFMPEG_DIR"]) / "ffmpeg")
        sizes = LARGE.Sizes(args.scale)
        print(f"writing {sizes.items()} media files and {args.clips} clips ...", file=sys.stderr)
        LARGE.write_tree(args.work / "media", sizes)
        tag_music(args.work / "media" / "music", ffmpeg)
        real_videos(args.work / "media", ffmpeg)
        make_clips(args.work / "real", args.clips, ffmpeg)
        for server in args.servers.split(","):
            print(f"measuring {server} ...", file=sys.stderr)
            {"foxden": run_foxden, "jellyfin": run_jellyfin}[server](args)
    report(args.work)


if __name__ == "__main__":
    main()
