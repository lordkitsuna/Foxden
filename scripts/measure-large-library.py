#!/usr/bin/env python3
"""Measures a Foxden server on a large synthetic library (PLAN P24.1).

Writes a media tree of tiny files with NFOs (unless it is there already
at the same size), runs the release server on a fresh database, adds a
movies, a TV and a music library, and records:
- the first scan's time and the server's peak memory (VmHWM);
- user data for several users, written directly into the database;
- the median and 95th percentile time of the requests jellyfin-web and
  foxden-web make, and of foxden-web's pages;
- unchanged rescans' times (`--rescans`, the median of them);
- the server's CPU time for each part (scan, the timed requests,
  rescans), steadier than wall time for comparing builds.
Prints a Markdown report (also written to <work>/report.md).

The files are not real media: every probe fails fast, so probing cost
on real files is not in these numbers.

Usage:
  scripts/measure-large-library.py --work DIR [--scale 1.0] [--runs 10]
Environment:
  DATABASE_URL  a PostgreSQL role that may create databases (the script
                makes and drops its own database, foxden_perf)
  PSQL          the psql command (default "psql"; split on spaces)
  FOXDEN_BIN    the server binary (default target/release/foxden)
"""

import argparse
import http.cookiejar
import json
import os
import shlex
import statistics
import subprocess
import sys
import time
import urllib.parse
import urllib.request
from pathlib import Path

DATABASE = "foxden_perf"
PORT = 38097
BASE = f"http://127.0.0.1:{PORT}"
AUTH = 'MediaBrowser Client="perf", Device="perf", DeviceId="perf-harness", Version="1"'
GENRES = ["Action", "Adventure", "Animation", "Comedy", "Crime", "Documentary",
          "Drama", "Family", "Fantasy", "History", "Horror", "Music", "Mystery",
          "Romance", "Science Fiction", "Thriller", "War", "Western", "Sport",
          "Biography"]


class Sizes:
    def __init__(self, scale):
        self.movies = int(10000 * scale)
        self.series = int(400 * scale)
        self.seasons = 5
        self.episodes = 24
        self.artists = int(1500 * scale)
        self.albums = 2
        self.tracks = 12
        self.people = int(20000 * scale)
        self.studios = 200

    def key(self):
        return (f"{self.movies}-{self.series}x{self.seasons}x{self.episodes}-"
                f"{self.artists}x{self.albums}x{self.tracks}-{self.people}")

    def items(self):
        return (self.movies + self.series * self.seasons * self.episodes
                + self.artists * self.albums * self.tracks)


def write(path, content):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content)


def person(number, sizes):
    return f"Person {number % sizes.people:05d}"


def write_tree(media, sizes):
    marker = media / ".sizes"
    if marker.exists() and marker.read_text() == sizes.key():
        return
    subprocess.run(["rm", "-rf", str(media)], check=True)
    for number in range(sizes.movies):
        year = 1960 + number % 64
        name = f"Movie Title {number:05d} ({year})"
        folder = media / "movies" / name
        write(folder / f"{name}.mkv", "x")
        genres = "".join(f"<genre>{GENRES[(number * 7 + k) % len(GENRES)]}</genre>"
                         for k in range(3))
        actors = "".join(
            f"<actor><name>{person(number * 13 + k * 101, sizes)}</name>"
            f"<role>Role {k}</role></actor>" for k in range(10))
        write(folder / "movie.nfo",
              f"<movie><title>Movie Title {number:05d}</title><year>{year}</year>"
              f"<rating>{(number % 90) / 10 + 1:.1f}</rating>"
              f"<mpaa>{['G', 'PG', 'PG-13', 'R'][number % 4]}</mpaa>{genres}"
              f"<studio>Studio {number % sizes.studios:03d}</studio>"
              f"<director>{person(number * 17, sizes)}</director>{actors}"
              f"<uniqueid type=\"tmdb\">{number}</uniqueid></movie>")
    for series in range(sizes.series):
        year = 1990 + series % 34
        root = media / "shows" / f"Show Title {series:04d} ({year})"
        cast = "".join(f"<actor><name>{person(series * 29 + k * 211, sizes)}</name></actor>"
                       for k in range(15))
        genres = "".join(f"<genre>{GENRES[(series * 3 + k) % len(GENRES)]}</genre>"
                         for k in range(2))
        write(root / "tvshow.nfo",
              f"<tvshow><title>Show Title {series:04d}</title><year>{year}</year>"
              f"{genres}<studio>Studio {series % sizes.studios:03d}</studio>{cast}"
              f"<uniqueid type=\"tvdb\">{series}</uniqueid></tvshow>")
        for season in range(1, sizes.seasons + 1):
            for episode in range(1, sizes.episodes + 1):
                write(root / f"Season {season:02d}"
                      / f"Show Title {series:04d} - S{season:02d}E{episode:02d} - Episode {episode}.mkv",
                      "x")
    for artist in range(sizes.artists):
        for album in range(sizes.albums):
            folder = media / "music" / f"Artist {artist:04d}" / f"Album {album} ({2000 + artist % 24})"
            for track in range(1, sizes.tracks + 1):
                write(folder / f"{track:02d} - Track {track}.flac", "x")
    marker.write_text(sizes.key())


def psql(sql, database):
    url = os.environ["DATABASE_URL"]
    command = shlex.split(os.environ.get("PSQL", "psql"))
    parsed = urllib.parse.urlparse(url)
    target = urllib.parse.urlunparse(parsed._replace(path=f"/{database}"))
    if os.environ.get("PSQL"):
        command += ["-d", database]
    else:
        command += [target]
    result = subprocess.run(command + ["-v", "ON_ERROR_STOP=1", "-Atc", sql],
                            capture_output=True, text=True, check=False)
    if result.returncode != 0:
        sys.exit(f"psql failed: {result.stderr}")
    return result.stdout.strip()


class Client:
    def __init__(self):
        self.token = None
        self.jar = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.jar))

    def call(self, method, path, body=None, form=None):
        headers = {"Authorization": AUTH}
        if self.token:
            headers["X-Emby-Token"] = self.token
        data = None
        if body is not None:
            data = json.dumps(body).encode()
            headers["Content-Type"] = "application/json"
        if form is not None:
            data = urllib.parse.urlencode(form).encode()
            headers["Content-Type"] = "application/x-www-form-urlencoded"
        request = urllib.request.Request(BASE + path, data=data, method=method, headers=headers)
        with self.opener.open(request, timeout=600) as response:
            return response.read()

    def json(self, path):
        return json.loads(self.call("GET", path))


def scan_libraries(client):
    """Runs the "Scan Media Library" task and waits for it: seconds."""
    tasks = client.json("/ScheduledTasks")
    task = next(task for task in tasks if task.get("Key") == "RefreshLibrary")
    started = time.time()
    client.call("POST", f"/ScheduledTasks/Running/{task['Id']}")
    return wait_until_idle(client, started)


def wait_until_idle(client, started):
    """Waits for the library scan task that ran after `started`."""
    polls = 0
    while True:
        time.sleep(0.5)
        polls += 1
        tasks = client.json("/ScheduledTasks")
        scan = next(task for task in tasks if task.get("Key") == "RefreshLibrary")
        result = scan.get("LastExecutionResult") or {}
        ended = result.get("EndTimeUtc")
        if scan["State"] == "Idle" and ended and parse_time(ended) >= started:
            return parse_time(ended) - parse_time(result["StartTimeUtc"])
        if polls % 20 == 0:
            print(f"  scan: {scan['State']} {scan.get('CurrentProgressPercentage')} {result}",
                  file=sys.stderr)


def parse_time(text):
    from datetime import datetime
    return datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp()


def cpu_seconds(pid):
    """The server's user and system CPU time so far (its own threads)."""
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")


def peak_memory(pid):
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith("VmHWM:"):
            return int(line.split()[1]) // 1024
    return 0


def timed(client, runs, method, path):
    client.call(method, path)
    times = []
    size = 0
    for _ in range(runs):
        start = time.perf_counter()
        size = len(client.call(method, path))
        times.append((time.perf_counter() - start) * 1000)
    times.sort()
    p95 = times[min(len(times) - 1, int(round(0.95 * (len(times) - 1))))]
    return statistics.median(times), p95, size


def add_user_data(user_ids):
    statements = []
    for user in user_ids:
        statements.append(f"""
INSERT INTO user_data (user_id, data_key, played, play_count, playback_position_ticks,
    last_played_date, is_favorite)
SELECT '{user}', i.user_data_key,
    abs(hashtext(i.id::text || '{user}')) % 100 < 20,
    CASE WHEN abs(hashtext(i.id::text || '{user}')) % 100 < 20 THEN 1 ELSE 0 END,
    CASE WHEN abs(hashtext(i.id::text || '{user}')) % 100 BETWEEN 20 AND 21
         THEN 6000000000 ELSE 0 END,
    now() - (abs(hashtext(i.id::text)) % 1000) * interval '1 hour',
    abs(hashtext(i.id::text || 'f' || '{user}')) % 100 < 5
FROM items i WHERE i.kind IN ('Movie', 'Audio')
ON CONFLICT DO NOTHING;
INSERT INTO user_data (user_id, data_key, played, play_count, last_played_date)
SELECT '{user}', e.user_data_key, true, 1,
    now() - (abs(hashtext(e.series_id::text)) % 1000) * interval '1 hour'
FROM items e
WHERE e.kind = 'Episode'
  AND abs(hashtext(e.series_id::text || '{user}')) % 100 < 30
  AND e.parent_index_number = 1
  AND e.index_number <= 5 + abs(hashtext(e.series_id::text)) % 15
ON CONFLICT DO NOTHING;""")
    psql("".join(statements) + "ANALYZE;", DATABASE)


def first_id(client, path):
    items = client.json(path)
    items = items["Items"] if isinstance(items, dict) else items
    return items[0]["Id"]


def requests(client, views, user, sizes):
    movies, shows, music = views["movies"], views["tvshows"], views["music"]
    fields = "Fields=PrimaryImageAspectRatio,MediaSourceCount,BasicSyncInfo&ImageTypeLimit=1&EnableImageTypes=Primary,Backdrop,Thumb"
    movie = first_id(client, f"/Items?ParentId={movies}&IncludeItemTypes=Movie&Recursive=true&Limit=1&StartIndex={sizes.movies // 2}")
    series = first_id(client, f"/Items?ParentId={shows}&IncludeItemTypes=Series&Recursive=true&Limit=1&StartIndex={sizes.series // 4}")
    season = first_id(client, f"/Shows/{series}/Seasons?userId={user}")
    album = first_id(client, f"/Items?ParentId={music}&IncludeItemTypes=MusicAlbum&Recursive=true&Limit=1&StartIndex={sizes.artists * sizes.albums // 3}")
    artist = first_id(client, f"/Artists/AlbumArtists?ParentId={music}&Limit=1&StartIndex={sizes.artists // 3}")
    someone = first_id(client, f"/Persons?Limit=1&searchTerm={urllib.parse.quote(person(1234, sizes))}")
    deep = max(0, sizes.movies - 1000)
    movie_list = f"/Items?ParentId={movies}&IncludeItemTypes=Movie&Recursive=true&{fields}"
    api = [
        ("views", "/UserViews"),
        ("resume", f"/UserItems/Resume?Limit=12&MediaTypes=Video&{fields}&EnableTotalRecordCount=false"),
        ("next up", f"/Shows/NextUp?Limit=24&{fields}&EnableTotalRecordCount=false&DisableFirstEpisode=false"),
        ("latest movies", f"/Items/Latest?ParentId={movies}&Limit=16&{fields}"),
        ("latest shows", f"/Items/Latest?ParentId={shows}&Limit=16&{fields}"),
        ("latest music", f"/Items/Latest?ParentId={music}&Limit=30&{fields}"),
        ("movies by name, page 1", f"{movie_list}&SortBy=SortName&SortOrder=Ascending&StartIndex=0&Limit=100"),
        ("movies by name, deep page", f"{movie_list}&SortBy=SortName&SortOrder=Ascending&StartIndex={deep}&Limit=100"),
        ("movies by date added", f"{movie_list}&SortBy=DateCreated,SortName&SortOrder=Descending&StartIndex=0&Limit=100"),
        ("movies by rating", f"{movie_list}&SortBy=CommunityRating,SortName&SortOrder=Descending&StartIndex=0&Limit=100"),
        ("movies random", f"{movie_list}&SortBy=Random&StartIndex=0&Limit=100"),
        ("movies unplayed", f"{movie_list}&Filters=IsUnplayed&SortBy=SortName&StartIndex=0&Limit=100"),
        ("movies of a genre", f"{movie_list}&Genres=Drama&SortBy=SortName&StartIndex=0&Limit=100"),
        ("movies favourites", f"{movie_list}&Filters=IsFavorite&SortBy=SortName&StartIndex=0&Limit=100"),
        ("movie filters", f"/Items/Filters?ParentId={movies}&IncludeItemTypes=Movie"),
        ("movie filters2", f"/Items/Filters2?ParentId={movies}&IncludeItemTypes=Movie"),
        ("series list", f"/Items?ParentId={shows}&IncludeItemTypes=Series&Recursive=true&{fields}&SortBy=SortName&StartIndex=0&Limit=100"),
        ("albums list", f"/Items?ParentId={music}&IncludeItemTypes=MusicAlbum&Recursive=true&{fields}&SortBy=SortName&StartIndex=0&Limit=100"),
        ("album artists", f"/Artists/AlbumArtists?ParentId={music}&{fields}&StartIndex=0&Limit=100"),
        ("genres", f"/Genres?ParentId={movies}&{fields}"),
        ("studios", f"/Studios?ParentId={movies}&{fields}"),
        ("persons", f"/Persons?Limit=100&{fields}"),
        ("search hints", "/Search/Hints?searchTerm=title%200012&Limit=24"),
        ("search items", f"/Items?searchTerm=title%200012&Recursive=true&Limit=24&{fields}"),
        ("movie", f"/Items/{movie}"),
        ("movie similar", f"/Items/{movie}/Similar?Limit=12&{fields}"),
        ("series", f"/Items/{series}"),
        ("seasons", f"/Shows/{series}/Seasons?{fields}"),
        ("season episodes", f"/Shows/{series}/Episodes?seasonId={season}&{fields}"),
        ("album tracks", f"/Items?ParentId={album}&SortBy=ParentIndexNumber,IndexNumber,SortName&{fields}"),
        ("artist", f"/Items/{artist}"),
        ("person", f"/Items/{someone}"),
        ("person's items", f"/Items?PersonIds={someone}&Recursive=true&{fields}&Limit=100"),
    ]
    web = [
        ("home", "/web/"),
        ("movies library", f"/web/library/{movies}"),
        ("movies library, deep page", f"/web/library/{movies}?sort=SortName&order=Ascending&start={deep}"),
        ("shows library", f"/web/library/{shows}"),
        ("music library", f"/web/library/{music}"),
        ("movie page", f"/web/item/{movie}"),
        ("series page", f"/web/item/{series}"),
        ("season page", f"/web/item/{season}"),
        ("album page", f"/web/item/{album}"),
        ("artist page", f"/web/item/{artist}"),
        ("person page", f"/web/item/{someone}"),
        ("search page", "/web/search?q=title%200012"),
    ]
    return api, web


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--work", required=True, type=Path)
    parser.add_argument("--scale", type=float, default=1.0)
    parser.add_argument("--runs", type=int, default=10)
    parser.add_argument("--rescans", type=int, default=1, help="unchanged rescans to time")
    parser.add_argument("--keep", action="store_true", help="leave the server running")
    parser.add_argument("--reuse", action="store_true",
                        help="time the requests on the last run's library, without scanning")
    args = parser.parse_args()
    sizes = Sizes(args.scale)
    work = args.work.resolve()
    media = work / "media"
    data = work / "data"
    if not args.reuse:
        print(f"writing {sizes.items()} media files ...", file=sys.stderr)
        write_tree(media, sizes)
        psql(f"DROP DATABASE IF EXISTS {DATABASE}", "postgres")
        psql(f"CREATE DATABASE {DATABASE}", "postgres")
        subprocess.run(["rm", "-rf", str(data)], check=True)
    url = urllib.parse.urlparse(os.environ["DATABASE_URL"])._replace(path=f"/{DATABASE}")
    binary = os.environ.get("FOXDEN_BIN", "target/release/foxden")
    log = open(work / "server.log", "w")
    server = subprocess.Popen(
        [binary, "--database-url", urllib.parse.urlunparse(url), "--datadir", str(data),
         "--bind", f"127.0.0.1:{PORT}", "--webdir", "crates/foxden-web/site"],
        stdout=log, stderr=subprocess.STDOUT)
    try:
        report = run(server, sizes, media, args)
    finally:
        if not args.keep:
            server.terminate()
            server.wait()
    (work / "report.md").write_text(report)
    print(report)


def run(server, sizes, media, args):
    runs = args.runs
    client = Client()
    for _ in range(120):
        try:
            client.call("GET", "/System/Info/Public")
            break
        except OSError:
            time.sleep(0.5)
    if args.reuse:
        return timings(client, sizes, runs, "Requests on the last run's library.")
    client.call("POST", "/Startup/Configuration", {"UICulture": "en-US", "MetadataCountryCode": "US",
                                                  "PreferredMetadataLanguage": "en"})
    client.call("GET", "/Startup/User")
    client.call("POST", "/Startup/User", {"Name": "admin", "Password": "pw"})
    client.call("POST", "/Startup/Complete")
    login = json.loads(client.call("POST", "/Users/AuthenticateByName", {"Username": "admin", "Pw": "pw"}))
    client.token = login["AccessToken"]
    user = login["User"]["Id"]
    users = [user]
    for number in range(4):
        created = json.loads(client.call("POST", "/Users/New", {"Name": f"viewer{number}", "Password": "pw"}))
        users.append(created["Id"])
    # No pictures taken from the videos: the files are not real videos,
    # and the background queue trying each would run through the timings.
    grabber_off = [{"Type": kind, "ImageFetchers": []} for kind in ("Movie", "Episode", "Video")]
    options = {"LibraryOptions": {"SaveLocalMetadata": False,
                                  "EnableChapterImageExtraction": False,
                                  "ExtractChapterImagesDuringLibraryScan": False,
                                  "EnableTrickplayImageExtraction": False,
                                  "ExtractTrickplayImagesDuringLibraryScan": False,
                                  "TypeOptions": grabber_off}}
    for name, kind in [("movies", "movies"), ("shows", "tvshows"), ("music", "music")]:
        query = urllib.parse.urlencode({"name": name, "collectionType": kind,
                                        "paths": str(media / name), "refreshLibrary": "false"})
        client.call("POST", f"/Library/VirtualFolders?{query}", options)
    cpu = cpu_seconds(server.pid)
    first_scan = scan_libraries(client)
    first_scan_cpu = cpu_seconds(server.pid) - cpu
    memory_after_scan = peak_memory(server.pid)
    counts = psql("SELECT kind || ' ' || count(*) FROM items GROUP BY kind ORDER BY kind", DATABASE)
    people = psql("SELECT count(*) FROM people", DATABASE)
    credits = psql("SELECT count(*) FROM item_people", DATABASE)
    add_user_data(users)
    user_rows = psql("SELECT count(*) FROM user_data", DATABASE)
    header = "\n".join([
        f"Library: {sizes.items()} media files ({sizes.key()}); items by kind: "
        + ", ".join(counts.splitlines()) + f"; {people} people, {credits} credits; "
        + f"{len(users)} users, {user_rows} user data rows.",
        "",
        f"First scan: {first_scan:.1f} s, server CPU {first_scan_cpu:.1f} s; "
        + f"server peak memory after it: {memory_after_scan} MiB.",
    ])
    cpu = cpu_seconds(server.pid)
    report = timings(client, sizes, runs, header)
    report += f"\nServer CPU for the timed requests: {cpu_seconds(server.pid) - cpu:.2f} s.\n"
    walls = []
    cpus = []
    for _ in range(args.rescans):
        cpu = cpu_seconds(server.pid)
        walls.append(scan_libraries(client))
        cpus.append(cpu_seconds(server.pid) - cpu)
    each = ", ".join(f"{wall:.1f} s ({used:.1f} s CPU)" for wall, used in zip(walls, cpus))
    return report + (f"\nUnchanged rescan, median of {args.rescans}: {statistics.median(walls):.1f} s, "
                     + f"server CPU {statistics.median(cpus):.1f} s ({each}); "
                     + f"server peak memory: {peak_memory(server.pid)} MiB.\n")


def timings(client, sizes, runs, header):
    """The report's tables: each request timed `runs` times, as the administrator."""
    if client.token is None:
        login = json.loads(client.call("POST", "/Users/AuthenticateByName", {"Username": "admin", "Pw": "pw"}))
        client.token = login["AccessToken"]
    user = client.json("/Users/Me")["Id"]
    views = {view["CollectionType"]: view["Id"] for view in client.json("/UserViews")["Items"]}
    api, web = requests(client, views, user, sizes)
    lines = [
        header,
        "",
        f"| API request ({runs} runs) | median ms | p95 ms | bytes |",
        "|---|---:|---:|---:|",
    ]
    for name, path in api:
        median, p95, size = timed(client, runs, "GET", path)
        lines.append(f"| {name} | {median:.1f} | {p95:.1f} | {size} |")
    client.call("POST", "/web/login", form={"username": "admin", "password": "pw"})
    lines += ["", f"| foxden-web page ({runs} runs) | median ms | p95 ms | bytes |", "|---|---:|---:|---:|"]
    for name, path in web:
        median, p95, size = timed(client, runs, "GET", path)
        lines.append(f"| {name} | {median:.1f} | {p95:.1f} | {size} |")
    return "\n".join(lines) + "\n"


if __name__ == "__main__":
    main()
