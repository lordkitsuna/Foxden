#!/usr/bin/env python3
"""Measures what a Foxden server uses: memory, CPU and GPU (PLAN P25.1).

Runs the release server on a fresh database over real media (read only:
nothing is written into the media folders), samples the server and its
child processes (ffmpeg) every second, and plays the way clients do:
PlaybackInfo, playback reports every ten seconds, direct streams read
at their bit rate after a 20 second head start, HLS segments fetched
30 seconds ahead of the play position (hls.js's buffer).

Scenarios (each: start, 10 s to settle, 60 s sampled, stop, 10 s rest):
- idle after start and after the first scan;
- direct play of one and of four videos, and of four music tracks;
- transcodes to 720p H.264 at 3 Mbit/s of one and of three videos on
  the GPU path, then again on ffmpeg (the server restarted with no
  Vulkan driver), and four music tracks transcoded to AAC.
With --large-work (the work folder of scripts/measure-large-library.py)
it also measures idle on that library: after start, after browsing and
after an unchanged rescan.

Prints a Markdown report (also written to <work>/resources.md).

Usage:
  scripts/measure-resources.py --work DIR --videos DIR --music DIR
      [--ffmpeg PATH] [--large-work DIR] [--only SCENARIO,...]
Environment:
  DATABASE_URL  a PostgreSQL role that may create databases (the script
                makes and drops its own database, foxden_resources)
  PSQL          the psql command (default "psql"; split on spaces)
  FOXDEN_BIN    the server binary (default target/release/foxden)
"""

import argparse
import json
import os
import shlex
import statistics
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

DATABASE = "foxden_resources"
LARGE_DATABASE = "foxden_perf"
PORT = 38098
BASE = f"http://127.0.0.1:{PORT}"
TICKS = 10_000_000
CLOCK_TICKS = os.sysconf("SC_CLK_TCK")
PAGE = os.sysconf("SC_PAGE_SIZE")
SETTLE = 10
SAMPLED = 60
REST = 10


def psql(sql, database):
    url = os.environ["DATABASE_URL"]
    command = shlex.split(os.environ.get("PSQL", "psql"))
    if os.environ.get("PSQL"):
        command += ["-d", database]
    else:
        parsed = urllib.parse.urlparse(url)
        command += [urllib.parse.urlunparse(parsed._replace(path=f"/{database}"))]
    result = subprocess.run(command + ["-v", "ON_ERROR_STOP=1", "-Atc", sql],
                            capture_output=True, text=True, check=False)
    if result.returncode != 0:
        sys.exit(f"psql failed: {result.stderr}")
    return result.stdout.strip()


class Client:
    """One device: its own id, token and session."""

    def __init__(self, device):
        self.device = device
        self.token = None

    def authorization(self):
        return (f'MediaBrowser Client="resources", Device="{self.device}", '
                f'DeviceId="{self.device}", Version="1"')

    def open(self, method, path, body=None):
        headers = {"Authorization": self.authorization()}
        if self.token:
            headers["X-Emby-Token"] = self.token
        data = None
        if body is not None:
            data = json.dumps(body).encode()
            headers["Content-Type"] = "application/json"
        url = path if path.startswith("http") else BASE + path
        request = urllib.request.Request(url, data=data, method=method, headers=headers)
        return urllib.request.urlopen(request, timeout=600)

    def call(self, method, path, body=None):
        with self.open(method, path, body) as response:
            return response.read()

    def json(self, path, body=None):
        return json.loads(self.call("POST" if body is not None else "GET", path, body))

    def sign_in(self):
        login = json.loads(self.call("POST", "/Users/AuthenticateByName",
                                     {"Username": "admin", "Pw": "pw"}))
        self.token = login["AccessToken"]
        return login["User"]["Id"]


# --- sampling -------------------------------------------------------------

def children(pid):
    """The pids below `pid`."""
    parents = {}
    for entry in Path("/proc").iterdir():
        if entry.name.isdigit():
            try:
                fields = (entry / "stat").read_text().rsplit(")", 1)[1].split()
            except OSError:
                continue
            parents.setdefault(int(fields[1]), []).append(int(entry.name))
    found, queue = [], [pid]
    while queue:
        for child in parents.get(queue.pop(), []):
            found.append(child)
            queue.append(child)
    return found


def cpu_ticks(pid):
    try:
        fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    except OSError:
        return 0
    return int(fields[11]) + int(fields[12])


def memory(pid):
    """Resident and proportional set sizes, MiB."""
    rss = pss = 0
    try:
        for line in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines():
            if line.startswith("Rss:"):
                rss = int(line.split()[1]) / 1024
            elif line.startswith("Pss:"):
                pss = int(line.split()[1]) / 1024
    except OSError:
        pass
    return rss, pss


def gpu_memory(pid):
    """GPU memory the process's DRM clients hold, MiB (fdinfo)."""
    clients = {}
    try:
        entries = list(Path(f"/proc/{pid}/fdinfo").iterdir())
    except OSError:
        return 0
    for entry in entries:
        try:
            text = entry.read_text()
        except OSError:
            continue
        if "drm-client-id" not in text:
            continue
        values = dict(line.split(":", 1) for line in text.splitlines() if ":" in line)
        total = 0
        for key, value in values.items():
            if key.startswith("drm-total-") or key.startswith("drm-memory-"):
                parts = value.split()
                if len(parts) == 2:
                    scale = {"KiB": 1 / 1024, "MiB": 1, "GiB": 1024}.get(parts[1], 0)
                    total += int(parts[0]) * scale
        clients[values["drm-client-id"].strip()] = total
    return sum(clients.values())


def gpu_busy_file():
    for card in sorted(Path("/sys/class/drm").glob("card*/device/gpu_busy_percent")):
        return card
    return None


class Sampler:
    """Samples the server once a second while running."""

    def __init__(self, pid):
        self.pid = pid
        self.busy = gpu_busy_file()
        self.samples = []
        self.stop = threading.Event()
        self.thread = threading.Thread(target=self.run, daemon=True)

    def run(self):
        last = None
        while not self.stop.is_set():
            now = time.monotonic()
            kids = children(self.pid)
            own = cpu_ticks(self.pid)
            kid_ticks = {kid: cpu_ticks(kid) for kid in kids}
            rss, pss = memory(self.pid)
            kid_rss = sum(memory(kid)[0] for kid in kids)
            busy = int(self.busy.read_text()) if self.busy else 0
            sample = {"time": now, "own": own, "kids": kid_ticks, "rss": rss, "pss": pss,
                      "kid_rss": kid_rss, "gpu_busy": busy, "gpu_memory": gpu_memory(self.pid)}
            if last:
                elapsed = now - last["time"]
                sample["cpu"] = (own - last["own"]) / CLOCK_TICKS / elapsed * 100
                used = sum(ticks - last["kids"].get(kid, 0) for kid, ticks in kid_ticks.items())
                sample["kid_cpu"] = used / CLOCK_TICKS / elapsed * 100
                self.samples.append(sample)
            last = sample
            self.stop.wait(1)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.stop.set()
        self.thread.join()

    def summary(self):
        def mean(key):
            return statistics.fmean(s[key] for s in self.samples)

        def median(key):
            return statistics.median(s[key] for s in self.samples)

        def peak(key):
            return max(s[key] for s in self.samples)
        return {
            "rss": median("rss"), "rss_peak": peak("rss"), "pss": median("pss"),
            "cpu": mean("cpu"), "kid_cpu": mean("kid_cpu"), "kid_rss": peak("kid_rss"),
            "gpu_busy": mean("gpu_busy"), "gpu_memory": peak("gpu_memory"),
        }


# --- playing ----------------------------------------------------------------

DIRECT_PROFILE = {
    "MaxStreamingBitrate": 120_000_000, "MaxStaticBitrate": 120_000_000,
    "MusicStreamingTranscodingBitrate": 384_000,
    "DirectPlayProfiles": [{"Container": "mkv,mp4,webm", "Type": "Video"},
                           {"Container": "flac,mp3,m4a,ogg,opus", "Type": "Audio"}],
    "TranscodingProfiles": [], "CodecProfiles": [], "SubtitleProfiles": [
        {"Format": "ass", "Method": "External"}, {"Format": "srt", "Method": "External"}],
}

TRANSCODE_PROFILE = {
    "MaxStreamingBitrate": 3_000_000, "MaxStaticBitrate": 3_000_000,
    "MusicStreamingTranscodingBitrate": 192_000,
    "DirectPlayProfiles": [],
    "TranscodingProfiles": [
        {"Container": "ts", "Type": "Video", "VideoCodec": "h264", "AudioCodec": "aac",
         "Context": "Streaming", "Protocol": "hls", "MaxAudioChannels": "2",
         "MinSegments": "1", "BreakOnNonKeyFrames": True},
        {"Container": "ts", "Type": "Audio", "AudioCodec": "aac", "Context": "Streaming",
         "Protocol": "hls", "MaxAudioChannels": "2", "BreakOnNonKeyFrames": True}],
    "CodecProfiles": [{"Type": "Video", "Codec": "h264", "Conditions": [
        {"Condition": "LessThanEqual", "Property": "Width", "Value": "1280",
         "IsRequired": False}]}],
    "SubtitleProfiles": [{"Format": "ass", "Method": "External"},
                         {"Format": "srt", "Method": "External"}],
}


class Player(threading.Thread):
    """Plays one item until stopped, as a client would."""

    def __init__(self, item, transcode):
        super().__init__(daemon=True)
        self.client = Client(f"resources-{item['Id'][:8]}-{'t' if transcode else 'd'}")
        self.item = item
        self.transcode = transcode
        self.stopping = threading.Event()
        self.segment_times = []
        self.method = None
        self.error = None

    def run(self):
        try:
            self.play()
        except Exception as error:  # reported with the scenario
            self.error = repr(error)

    def play(self):
        profile = TRANSCODE_PROFILE if self.transcode else DIRECT_PROFILE
        info = self.client.json(f"/Items/{self.item['Id']}/PlaybackInfo", {
            "DeviceProfile": profile, "MaxStreamingBitrate": profile["MaxStreamingBitrate"],
            "StartTimeTicks": 0, "IsPlayback": True, "AutoOpenLiveStream": True,
            "EnableDirectPlay": not self.transcode, "EnableDirectStream": not self.transcode,
            "EnableTranscoding": True, "AllowVideoStreamCopy": not self.transcode,
            "AllowAudioStreamCopy": True})
        source = info["MediaSources"][0]
        self.session = info["PlaySessionId"]
        self.source = source["Id"]
        if source.get("TranscodingUrl"):
            self.method = "Transcode"
        else:
            self.method = "DirectPlay"
        self.report("/Sessions/Playing", 0)
        self.started = time.monotonic()
        reporter = threading.Thread(target=self.report_progress, daemon=True)
        reporter.start()
        try:
            if self.method == "Transcode":
                self.play_hls(source["TranscodingUrl"])
            else:
                kind = "Audio" if self.item["Type"] == "Audio" else "Videos"
                query = urllib.parse.urlencode({"static": "true", "mediaSourceId": self.source,
                                                "playSessionId": self.session})
                self.play_static(f"/{kind}/{self.item['Id']}/stream?{query}",
                                 source.get("Bitrate") or 5_000_000)
        finally:
            self.report("/Sessions/Playing/Stopped", self.position())
            if self.method == "Transcode":
                query = urllib.parse.urlencode({"deviceId": self.client.device,
                                                "playSessionId": self.session})
                self.client.call("DELETE", f"/Videos/ActiveEncodings?{query}")

    def position(self):
        return int((time.monotonic() - self.started) * TICKS)

    def report(self, path, ticks):
        self.client.call("POST", path, {
            "ItemId": self.item["Id"], "MediaSourceId": self.source,
            "PlaySessionId": self.session, "PositionTicks": ticks, "CanSeek": True,
            "IsPaused": False, "PlayMethod": self.method, "EventName": "timeupdate"})

    def report_progress(self):
        while not self.stopping.wait(10):
            self.report("/Sessions/Playing/Progress", self.position())

    def play_static(self, path, bitrate):
        ahead = 20
        with self.client.open("GET", path) as response:
            read = 0
            while not self.stopping.is_set():
                allowed = (time.monotonic() - self.started + ahead) * bitrate / 8
                if read >= allowed:
                    self.stopping.wait(0.2)
                    continue
                chunk = response.read(min(256 * 1024, int(allowed - read) + 1))
                if not chunk:
                    self.stopping.wait()
                    return
                read += len(chunk)

    def play_hls(self, master_path):
        master = self.client.call("GET", master_path).decode()
        master_url = BASE + master_path
        variant = next(line for line in master.splitlines() if line and not line.startswith("#"))
        variant_url = urllib.parse.urljoin(master_url, variant)
        playlist = self.client.call("GET", variant_url).decode()
        segments, duration = [], 0.0
        for line in playlist.splitlines():
            if line.startswith("#EXTINF:"):
                duration = float(line[8:].split(",")[0])
            elif line and not line.startswith("#"):
                segments.append((urllib.parse.urljoin(variant_url, line), duration))
        buffered = 0.0
        for url, length in segments:
            while not self.stopping.is_set() and buffered > time.monotonic() - self.started + 30:
                self.stopping.wait(0.2)
            if self.stopping.is_set():
                return
            start = time.perf_counter()
            self.client.call("GET", url)
            self.segment_times.append(time.perf_counter() - start)
            buffered += length
        self.stopping.wait()


# --- server -------------------------------------------------------------------

class Server:
    def __init__(self, work, database, data, ffmpeg, gpu=True, log_name="server.log"):
        url = urllib.parse.urlparse(os.environ["DATABASE_URL"])._replace(path=f"/{database}")
        binary = os.environ.get("FOXDEN_BIN", "target/release/foxden")
        environment = dict(os.environ)
        if not gpu:
            environment["VK_DRIVER_FILES"] = "/nonexistent.json"
            environment["VK_ICD_FILENAMES"] = "/nonexistent.json"
        command = [binary, "--database-url", urllib.parse.urlunparse(url),
                   "--datadir", str(data), "--bind", f"127.0.0.1:{PORT}",
                   "--webdir", "crates/foxden-web/site"]
        if ffmpeg:
            command += ["--ffmpeg", ffmpeg]
        self.log = open(work / log_name, "a")
        self.process = subprocess.Popen(command, stdout=self.log, stderr=subprocess.STDOUT,
                                        env=environment)
        probe = Client("resources-probe")
        for _ in range(240):
            try:
                probe.call("GET", "/System/Info/Public")
                return
            except OSError:
                time.sleep(0.25)
        sys.exit("the server did not start")

    @property
    def pid(self):
        return self.process.pid

    def stop(self):
        self.process.terminate()
        self.process.wait()
        self.log.close()


def scan_libraries(client):
    tasks = client.json("/ScheduledTasks")
    task = next(task for task in tasks if task.get("Key") == "RefreshLibrary")
    started = time.time()
    client.call("POST", f"/ScheduledTasks/Running/{task['Id']}")
    while True:
        time.sleep(1)
        scan = next(task for task in client.json("/ScheduledTasks")
                    if task.get("Key") == "RefreshLibrary")
        result = scan.get("LastExecutionResult") or {}
        ended = result.get("EndTimeUtc")
        if scan["State"] == "Idle" and ended and parse_time(ended) >= started:
            return parse_time(ended) - parse_time(result["StartTimeUtc"])


def wait_for_tasks(client, server):
    """Waits until no task runs and no child process is left (the
    tasks queued after a scan); seconds waited."""
    started = time.monotonic()
    quiet = 0
    while quiet < 5:
        time.sleep(1)
        running = [task for task in client.json("/ScheduledTasks") if task["State"] != "Idle"]
        quiet = 0 if running or children(server.pid) else quiet + 1
    return time.monotonic() - started - 5


def parse_time(text):
    from datetime import datetime
    return datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp()


def set_up(client, videos, music):
    client.call("POST", "/Startup/Configuration", {
        "UICulture": "en-US", "MetadataCountryCode": "US", "PreferredMetadataLanguage": "en"})
    client.call("GET", "/Startup/User")
    client.call("POST", "/Startup/User", {"Name": "admin", "Password": "pw"})
    client.call("POST", "/Startup/Complete")
    client.sign_in()
    # Nothing written beside the media, and no background picture work
    # (trickplay, chapter images, screen grabs) running through the samples.
    grabber_off = [{"Type": kind, "ImageFetchers": []} for kind in ("Movie", "Episode", "Video")]
    options = {"LibraryOptions": {
        "SaveLocalMetadata": False, "SaveLyricsToMediaFolder": False,
        "SaveSubtitlesWithMedia": False, "SaveTrickplayWithMedia": False,
        "EnableChapterImageExtraction": False, "ExtractChapterImagesDuringLibraryScan": False,
        "EnableTrickplayImageExtraction": False,
        "ExtractTrickplayImagesDuringLibraryScan": False, "TypeOptions": grabber_off}}
    for name, kind, path in [("videos", "tvshows", videos), ("music", "music", music)]:
        query = urllib.parse.urlencode({"name": name, "collectionType": kind,
                                        "paths": str(path), "refreshLibrary": "false"})
        client.call("POST", f"/Library/VirtualFolders?{query}", options)
    return scan_libraries(client)


def pick(client, user, kind, count, wanted):
    query = urllib.parse.urlencode({"IncludeItemTypes": kind, "Recursive": "true",
                                    "Fields": "MediaSources", "SortBy": "SortName",
                                    "Limit": "2000"})
    items = client.json(f"/Users/{user}/Items?{query}")["Items"]
    chosen, parents = [], set()
    for item in items:
        sources = item.get("MediaSources") or []
        if not sources or not wanted(sources[0]):
            continue
        parent = item.get("SeriesId") or item.get("AlbumId")
        if parent in parents:
            continue
        parents.add(parent)
        chosen.append(item)
        if len(chosen) == count:
            return chosen
    sys.exit(f"only {len(chosen)} {kind} items fit")


def h264_aac(source):
    streams = source.get("MediaStreams") or []
    video = [s for s in streams if s["Type"] == "Video"]
    audio = [s for s in streams if s["Type"] == "Audio"]
    return (video and video[0].get("Codec") == "h264" and video[0].get("Height") == 1080
            and audio and audio[0].get("Codec") == "aac")


def flac(source):
    return source.get("Container") == "flac"


def measure(server, name, players=()):
    """Runs a scenario; its row."""
    # One at a time: parallel sign-ins from one address are refused.
    for player in players:
        player.client.sign_in()
    for player in players:
        player.start()
    time.sleep(SETTLE)
    with Sampler(server.pid) as sampler:
        time.sleep(SAMPLED)
    for player in players:
        player.stopping.set()
    for player in players:
        player.join(timeout=30)
    row = sampler.summary()
    row["name"] = name
    methods = sorted({player.method for player in players if player.method})
    errors = [player.error for player in players if player.error]
    times = [t for player in players for t in player.segment_times]
    row["note"] = ", ".join(methods + ([f"segment median {statistics.median(times):.2f} s, "
                                        f"max {max(times):.2f} s"] if times else [])
                            + [f"errors: {errors}"] * bool(errors))
    print(f"  {format_row(row)}", file=sys.stderr)
    time.sleep(REST)
    return row


def format_row(row):
    return (f"| {row['name']} | {row['rss']:.0f} | {row['rss_peak']:.0f} | {row['pss']:.0f} "
            f"| {row['cpu']:.1f} | {row['kid_cpu']:.0f} | {row['kid_rss']:.0f} "
            f"| {row['gpu_busy']:.0f} | {row['gpu_memory']:.0f} | {row['note']} |")


HEADER = ("| Scenario | RSS MiB (median) | RSS peak | PSS MiB | server CPU % | ffmpeg CPU % "
          "| ffmpeg RSS MiB | GPU busy % | GPU memory MiB | notes |\n"
          "|---|---:|---:|---:|---:|---:|---:|---:|---:|---|")


def media_run(args, work, wanted):
    psql(f"DROP DATABASE IF EXISTS {DATABASE}", "postgres")
    psql(f"CREATE DATABASE {DATABASE}", "postgres")
    data = work / "data"
    subprocess.run(["rm", "-rf", str(data)], check=True)
    rows = []
    server = Server(work, DATABASE, data, args.ffmpeg)
    try:
        admin = Client("resources-admin")
        if want(wanted, "idle-start"):
            rows.append(measure(server, "idle, just started (empty)"))
        scan = set_up(admin, args.videos, args.music)
        user = admin.sign_in()
        counts = psql("SELECT kind || ' ' || count(*) FROM items "
                      "WHERE kind IN ('Episode', 'Audio') GROUP BY kind ORDER BY kind", DATABASE)
        after_scan = wait_for_tasks(admin, server)
        print(f"scan {scan:.1f} s, then tasks {after_scan:.0f} s; {counts}", file=sys.stderr)
        rows.append(measure(server, "idle, after the scan"))
        videos = pick(admin, user, "Episode", 4, h264_aac)
        tracks = pick(admin, user, "Audio", 4, flac)
        if want(wanted, "direct"):
            rows.append(measure(server, "direct play, 1 video",
                                [Player(videos[0], False)]))
            rows.append(measure(server, "direct play, 4 videos",
                                [Player(item, False) for item in videos]))
            rows.append(measure(server, "direct play, 4 music tracks",
                                [Player(item, False) for item in tracks]))
        if want(wanted, "gpu"):
            rows.append(measure(server, "transcode 720p, 1 video, GPU path",
                                [Player(videos[0], True)]))
            rows.append(measure(server, "transcode 720p, 3 videos, GPU path",
                                [Player(item, True) for item in videos[:3]]))
        if want(wanted, "music-transcode"):
            rows.append(measure(server, "transcode to AAC, 4 music tracks",
                                [Player(item, True) for item in tracks]))
        rows.append(measure(server, "idle, after playing"))
        if want(wanted, "ffmpeg"):
            server.stop()
            server = Server(work, DATABASE, data, args.ffmpeg, gpu=False)
            rows.append(measure(server, "transcode 720p, 1 video, ffmpeg",
                                [Player(videos[0], True)]))
            rows.append(measure(server, "transcode 720p, 3 videos, ffmpeg",
                                [Player(item, True) for item in videos[:3]]))
    finally:
        server.stop()
    return (f"Library: {counts.replace(chr(10), ', ')}; scan {scan:.1f} s, then the tasks "
            f"it queued (intro detection) {after_scan:.0f} s.\n\n"
            + HEADER + "\n" + "\n".join(format_row(row) for row in rows) + "\n")


def large_run(args, work):
    large = args.large_work.resolve()
    server = Server(work, LARGE_DATABASE, large / "data", args.ffmpeg, log_name="large.log")
    rows = []
    try:
        rows.append(measure(server, "120k items, idle after start"))
        client = Client("resources-browse")
        user = client.sign_in()
        browse = [f"/Users/{user}/Views", f"/Shows/NextUp?userId={user}&limit=24",
                  f"/Users/{user}/Items/Latest?limit=16",
                  f"/UserItems/Resume?userId={user}&limit=12",
                  f"/Users/{user}/Items?Recursive=true&IncludeItemTypes=Movie&Limit=100"
                  "&SortBy=SortName&Fields=PrimaryImageAspectRatio",
                  "/web/", "/web/home"]
        for _ in range(20):
            for path in browse:
                try:
                    client.call("GET", path)
                except urllib.error.HTTPError:
                    pass
        rows.append(measure(server, "120k items, idle after browsing"))
        rescan = scan_libraries(client)
        wait_for_tasks(client, server)
        rows.append(measure(server, f"120k items, idle after a rescan ({rescan:.0f} s)"))
    finally:
        server.stop()
    return HEADER + "\n" + "\n".join(format_row(row) for row in rows) + "\n"


def want(wanted, name):
    return not wanted or name in wanted


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--work", required=True, type=Path)
    parser.add_argument("--videos", required=True, type=Path)
    parser.add_argument("--music", required=True, type=Path)
    parser.add_argument("--ffmpeg")
    parser.add_argument("--large-work", type=Path)
    parser.add_argument("--seconds", type=int, default=60, help="seconds sampled")
    parser.add_argument("--only", default="",
                        help="comma-separated: idle-start, direct, gpu, music-transcode, "
                             "ffmpeg, media, large")
    args = parser.parse_args()
    global SAMPLED
    SAMPLED = args.seconds
    wanted = {name for name in args.only.split(",") if name}
    work = args.work.resolve()
    work.mkdir(parents=True, exist_ok=True)
    report = ""
    if not wanted or wanted - {"large"}:
        report += media_run(args, work, wanted - {"media"})
    if args.large_work and want(wanted, "large"):
        report += "\n" + large_run(args, work)
    (work / "resources.md").write_text(report)
    print(report)


if __name__ == "__main__":
    main()
