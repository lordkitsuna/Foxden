//! Jellyfin's ignore rule tests (`IgnorePatternsTests`,
//! `CoreResolutionIgnoreRuleTest`, `DotIgnoreIgnoreRuleTest`).

use foxden_library::ignore;
use foxden_library::ignore::DotIgnoreRules;
use foxden_library::ignore::ParentKind;

#[test]
fn path_ignored() {
    let cases = [
        ("/media/small.jpg", true),
        ("/media/albumart.jpg", true),
        ("/media/movie.sample.mp4", true),
        ("/media/movie/sample.mp4", true),
        ("/media/movie/sample/movie.mp4", true),
        ("/foo/sample/bar/baz.mkv", false),
        ("/media/movies/the sample/the sample.mkv", false),
        ("/media/movies/sampler.mkv", false),
        ("/media/movies/#Recycle/test.txt", true),
        ("/media/movies/#recycle/", true),
        ("/media/movies/#recycle", true),
        ("thumbs.db", true),
        (r"C:\media\movies\movie.avi", false),
        ("/media/.hiddendir/file.mp4", false),
        ("/media/dir/.hiddenfile.mp4", true),
        ("/media/dir/._macjunk.mp4", true),
        ("/volume1/video/Series/@eaDir", true),
        ("/volume1/video/Series/@eaDir/file.txt", true),
        ("/directory/@Recycle", true),
        ("/directory/@Recycle/file.mp3", true),
        ("/media/movies/.@__thumb", true),
        ("/media/movies/.@__thumb/foo-bar-thumbnail.png", true),
        ("/media/music/Foo B.A.R./epic.flac", false),
        ("/media/music/Foo B.A.R", false),
        ("/media/music/Foo B.A.R.", false),
        ("/movies/.zfs/snapshot/AutoM-2023-09", true),
    ];
    for (path, expected) in cases {
        assert_eq!(ignore::is_ignored_path(path), expected, "{path}");
    }
}

// `CoreResolutionIgnoreRuleTest`. `TestApplicationFolder` is not ported:
// libraries are rows, so no media lies below a program data root
// (ADR 0014). An `AggregateFolder` or top parent is `ParentKind::Library`;
// `null` and `UserRootFolder` parents do not occur inside media folders.

#[test]
fn test_top_level_directory() {
    assert!(
        !ignore::is_core_ignored("Series/Extras", true, ParentKind::Library),
        "top level"
    );
    assert!(
        !ignore::is_core_ignored("Series/Extras/Extras", true, ParentKind::Library),
        "top parent"
    );
}

#[test]
fn test_ignore_patterns() {
    assert!(
        !ignore::is_core_ignored("/Media/big.jpg", false, ParentKind::Folder),
        "big"
    );
    assert!(
        ignore::is_core_ignored("/Media/small.jpg", false, ParentKind::Folder),
        "small"
    );
    assert!(
        ignore::is_core_ignored("/Media/small.jpg", false, ParentKind::Library),
        "patterns first"
    );
}

#[test]
fn test_extras_types_folder_names() {
    assert!(
        !ignore::is_core_ignored("/Movies/Up/extras", true, ParentKind::Library),
        "top level"
    );
    assert!(
        ignore::is_core_ignored("/Movies/Up/extras", true, ParentKind::Folder),
        "below it"
    );
    assert!(
        ignore::is_core_ignored("/Movies/Up/Trailers", true, ParentKind::Folder),
        "any extras name"
    );
    assert!(
        !ignore::is_core_ignored("/Movies/Up/extras", false, ParentKind::Folder),
        "files keep it"
    );
}

#[test]
fn test_theme_song() {
    assert!(
        !ignore::is_core_ignored("/Movies/Up/intro.mp3", false, ParentKind::Folder),
        "intro"
    );
    assert!(
        ignore::is_core_ignored("/Movies/Up/theme.mp3", false, ParentKind::Folder),
        "theme"
    );
    assert!(
        ignore::is_core_ignored("/Movies/Up/theme.FLAC", false, ParentKind::Library),
        "extension case ignored"
    );
    assert!(
        !ignore::is_core_ignored("/Music/Up/Theme.mp3", false, ParentKind::Folder),
        "the stem compared ordinally, as Jellyfin does"
    );
    assert!(
        !ignore::is_core_ignored("/Movies/Up/theme.mkv", false, ParentKind::Folder),
        "video"
    );
}

const RULE_1: &[&str] = &["SPs"];
const RULE_2: &[&str] = &["SPs", "!thebestshot.mkv"];
const RULE_3: &[&str] = &[
    "*.txt",
    r"{\colortbl;\red255\green255\blue255;}",
    "videos/",
    r"\invalid\escape\sequence",
    "*.mkv",
];
const RULE_4: &[&str] = &[
    r"{\colortbl;\red255\green255\blue255;}",
    r"\invalid\escape\sequence",
];

fn check(rules: &[&str], path: &str, is_directory: bool) -> bool {
    DotIgnoreRules::parse(&rules.join("\n")).is_ignored(path, is_directory)
}

#[test]
fn check_ignore_rules_returns_expected_result() {
    let cases: [(&[&str], &str, bool); 16] = [
        (RULE_1, "f:/cd/sps/ffffff.mkv", true),
        (RULE_1, "cd/sps/ffffff.mkv", true),
        (RULE_1, "/cd/sps/ffffff.mkv", true),
        (RULE_2, "f:/cd/sps/ffffff.mkv", true),
        (RULE_2, "cd/sps/ffffff.mkv", true),
        (RULE_2, "/cd/sps/ffffff.mkv", true),
        (RULE_2, "f:/cd/sps/thebestshot.mkv", false),
        (RULE_2, "cd/sps/thebestshot.mkv", false),
        (RULE_2, "/cd/sps/thebestshot.mkv", false),
        (RULE_3, "test.txt", true),
        (RULE_3, "videos/movie.mp4", true),
        (RULE_3, "movie.mkv", true),
        (RULE_3, "test.mp3", false),
        (RULE_4, "any-file.txt", true),
        (RULE_4, "any/path/to/file.mkv", true),
        (RULE_1, "/cd/other/ffffff.mkv", false),
    ];
    for (rules, path, expected) in cases {
        assert_eq!(check(rules, path, false), expected, "{rules:?} {path}");
    }
}

/// Jellyfin turns `\` into `/` on Windows only; we run on Unix, so the
/// test normalizes first, as `normalizePath: true` does.
#[test]
fn check_ignore_rules_with_windows_paths_normalizes_backslashes() {
    let cases: [(&[&str], &str, bool); 8] = [
        (RULE_1, r"C:\cd\sps\ffffff.mkv", true),
        (RULE_1, r"D:\media\sps\movie.mkv", true),
        (RULE_1, r"\\server\share\sps\file.mkv", true),
        (RULE_2, r"C:\cd\sps\ffffff.mkv", true),
        (RULE_2, r"C:\cd\sps\thebestshot.mkv", false),
        (RULE_3, r"C:\videos\movie.mp4", true),
        (RULE_3, r"D:\documents\test.txt", true),
        (RULE_3, r"E:\music\song.mp3", false),
    ];
    for (rules, path, expected) in cases {
        let normalized = path.replace('\\', "/");
        assert_eq!(
            check(rules, &normalized, false),
            expected,
            "{rules:?} {path}"
        );
    }
}

#[test]
fn check_ignore_rules_with_windows_paths_without_normalization_does_not_match() {
    for path in [r"C:\cd\sps\ffffff.mkv", r"D:\media\sps\movie.mkv"] {
        assert!(!check(RULE_1, path, false), "{path}");
    }
}

#[test]
fn ignore_files_follow_gitignore_shapes() {
    assert!(
        check(&[], "/m/a.mkv", false),
        "an empty file ignores everything"
    );
    assert!(check(&["   "], "/m/a.mkv", false), "so does a blank one");
    assert!(
        !check(&["# just a comment"], "/m/a.mkv", false),
        "comments are rules"
    );
    assert!(
        check(&["extras/"], "/m/Extras", true),
        "folder rule, folder"
    );
    assert!(
        !check(&["extras/"], "/m/extras", false),
        "folder rule, file"
    );
    assert!(
        check(&["*.nfo", "!keep.nfo"], "/m/x.NFO", false),
        "case ignored"
    );
    assert!(
        !check(&["*.nfo", "!keep.nfo"], "/m/keep.nfo", false),
        "re-included"
    );
    assert!(
        check(&["/m/sub"], "/m/sub/file.mkv", false),
        "anchored below"
    );
    assert!(
        !check(&["/sub"], "/m/sub/file.mkv", false),
        "anchored at the start"
    );
    assert!(check(&["m/**/b?.mkv"], "/m/x/y/b1.mkv", false), "any depth");
    assert!(check(&["[ab]*.mkv"], "/m/b1.mkv", false), "class");
    assert!(!check(&["[!ab]*.mkv"], "/m/b1.mkv", false), "negated class");
}

/// Patterns come from `.ignore` files in the media folders: ones that
/// backtracking would take exponential time over end at once.
#[test]
fn many_runs_match_in_linear_time() {
    let name = format!("{}.mkv", "a".repeat(200));
    let started = std::time::Instant::now();
    assert!(!check(&["*a*a*a*a*a*a*a*a*a*a*a*a*b"], &name, false));
    assert!(!check(
        &["**/a/**/a/**/a/**/a/**/a/**/b"],
        &"a/".repeat(60),
        true
    ));
    assert!(check(&["*a*a*a*a*a*a*a*a*a*a*a*a*"], &name, false));
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
}

#[test]
fn runs_and_single_characters() {
    for (rule, path, ignored) in [
        ("*.mkv", "movie.mkv", true),
        ("*.mkv", "movie.mkv.part", false),
        ("m?vie*", "movie.mkv", true),
        ("*ov*e.*", "movie.mkv", true),
        ("*x*", "movie.mkv", false),
        ("a/**/b", "a/b", true),
        ("a/**/b", "a/x/y/b", true),
        ("a/**/b", "a/x/y/c", false),
        ("/a/*/c", "a/b/c", true),
        ("/a/*/c", "a/b/x/c", false),
    ] {
        assert_eq!(check(&[rule], path, false), ignored, "{rule} {path}");
    }
}
