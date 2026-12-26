//! `StemIndex`: a folder's files by their names without extension,
//! folded as .NET's ordinal ignore case compares them and sorted, so a
//! video finds the files whose name starts with its own by a binary
//! search instead of trying every file of its folder.
//! `external_path_parser::external_files` matches only among those.

use foxden_core::ordinal_ignore_case;

/// A file's folded stem and its position in the listing.
#[derive(Debug)]
struct FoldedStem {
    stem: String,
    position: usize,
}

/// One folder listing's files by folded stem.
#[derive(Debug, Default)]
pub(crate) struct StemIndex {
    /// Sorted by stem.
    sorted: Vec<FoldedStem>,
}

impl StemIndex {
    /// The index of `files`, full paths.
    pub(crate) fn new(files: &[String]) -> Self {
        let mut sorted = Vec::with_capacity(files.len());
        for (position, file) in files.iter().enumerate() {
            sorted.push(FoldedStem {
                stem: ordinal_ignore_case::fold(stem_of(file)),
                position,
            });
        }
        sorted.sort_by(|left, right| left.stem.cmp(&right.stem));
        Self { sorted }
    }

    /// The positions, in listing order, of the files whose stem starts
    /// with the stem of `video_path`, ignoring case (character by
    /// character, as `GetExternalFiles` compares).
    pub(crate) fn starting_like(&self, video_path: &str) -> Vec<usize> {
        let prefix = ordinal_ignore_case::fold(stem_of(video_path));
        // Strings with a prefix sort together, from the prefix itself on.
        let first = self
            .sorted
            .partition_point(|entry| entry.stem.as_str() < prefix.as_str());
        let mut positions = Vec::new();
        for entry in &self.sorted[first..] {
            if !entry.stem.starts_with(&prefix) {
                break;
            }
            positions.push(entry.position);
        }
        positions.sort_unstable();
        positions
    }
}

/// `Path.GetFileNameWithoutExtension`, as `external_path_parser` takes
/// it (a `\` ends the folder part too).
fn stem_of(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rfind('.') {
        Some(dot) => &name[..dot],
        None => name,
    }
}

#[cfg(test)]
mod tests {
    use foxden_naming::ExternalKind;
    use foxden_naming::external_path_parser;

    use super::StemIndex;

    #[test]
    fn files_starting_like_the_video_are_found_in_listing_order() {
        let files: Vec<String> = [
            "/m/Show - S01E01.en.srt",
            "/m/Show - S01E01.mkv",
            "/m/show - s01e01.forced.ass",
            "/m/Show - S01E010.srt",
            "/m/Show - S01E02.srt",
            "/m/Show - S01E0.srt",
            "/m/a\\Show - S01E01.de.srt",
            "/m/SHOW - S01E01",
            "/m/poster.jpg",
            "/m/Émile.srt",
        ]
        .map(str::to_owned)
        .to_vec();
        let index = StemIndex::new(&files);
        assert_eq!(
            index.starting_like("/m/Show - S01E01.mkv"),
            [0, 1, 2, 3, 6, 7],
            "the stem's start, any case; a name cut at a backslash too"
        );
        assert_eq!(index.starting_like("/m/ÉMILE.mkv"), [9]);
        assert_eq!(index.starting_like("/m/Nothing.mkv"), Vec::<usize>::new());
        assert_eq!(
            StemIndex::default().starting_like("/m/a.mkv"),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn matching_among_them_finds_what_matching_among_all_does() {
        let files: Vec<String> = [
            "/m/Movie (2020).mkv",
            "/m/Movie (2020).en.srt",
            "/m/movie (2020).EN.forced.srt",
            "/m/Movie (2020) - 2160p.mkv",
            "/m/Movie (2020) - 2160p.en.srt",
            "/m/Movie (2020)x.srt",
            "/m/Movie (2020).sdh.de.ass",
            "/m/Movie (2020).commentary.mka",
            "/m/Other.srt",
        ]
        .map(str::to_owned)
        .to_vec();
        let index = StemIndex::new(&files);
        for video in ["/m/Movie (2020).mkv", "/m/Movie (2020) - 2160p.mkv"] {
            let mut candidates = Vec::new();
            for position in index.starting_like(video) {
                candidates.push(files[position].clone());
            }
            for kind in [ExternalKind::Subtitle, ExternalKind::Audio] {
                assert_eq!(
                    external_path_parser::external_files(video, &candidates, kind),
                    external_path_parser::external_files(video, &files, kind),
                    "{video} {kind:?}"
                );
            }
        }
    }
}
