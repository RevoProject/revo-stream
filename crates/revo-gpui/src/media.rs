//! Media and text files dropped on the window, and the source each one
//! becomes.

use std::{collections::HashMap, path::Path};

const IMAGES: [&str; 9] = [
    "png", "jpg", "jpeg", "jfif", "bmp", "gif", "webp", "tga", "tif",
];
const VIDEOS: [&str; 12] = [
    "mp4", "mkv", "mov", "avi", "webm", "flv", "ts", "m4v", "wmv", "mpg", "mpeg", "ogv",
];
const TEXT: [&str; 3] = ["txt", "log", "md"];
const AUDIO: [&str; 8] = ["mp3", "wav", "ogg", "flac", "m4a", "aac", "opus", "wma"];

/// What a dropped file is shown as: the libobs source type and the settings
/// that point it at the file. `None` for files that are no media.
pub fn source_for(path: &Path) -> Option<(&'static str, HashMap<String, String>)> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let extension = extension.as_str();
    let file = path.to_string_lossy().into_owned();
    if IMAGES.contains(&extension) || extension == "tiff" {
        return Some(("image_source", HashMap::from([("file".to_string(), file)])));
    }
    if VIDEOS.contains(&extension) || AUDIO.contains(&extension) {
        return Some((
            "ffmpeg_source",
            HashMap::from([
                ("local_file".to_string(), file),
                ("is_local_file".to_string(), "true".to_string()),
            ]),
        ));
    }
    if TEXT.contains(&extension) {
        return Some((
            "text_ft2_source_v2",
            HashMap::from([
                ("text_file".to_string(), file),
                ("from_file".to_string(), "true".to_string()),
            ]),
        ));
    }
    None
}

/// The file name without its extension, made different from `taken`.
pub fn source_name(path: &Path, taken: &[String]) -> String {
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().trim().to_string())
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| "Media".to_string());
    let mut name = stem.clone();
    let mut number = 1;
    while taken.contains(&name) {
        number += 1;
        name = format!("{stem} {number}");
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_and_clips_become_their_sources() {
        let (kind, params) = source_for(Path::new("/tmp/Logo.PNG")).unwrap();
        assert_eq!(kind, "image_source");
        assert_eq!(params["file"], "/tmp/Logo.PNG");

        let (kind, params) = source_for(Path::new("/tmp/clip.mkv")).unwrap();
        assert_eq!(kind, "ffmpeg_source");
        assert_eq!(params["local_file"], "/tmp/clip.mkv");
        assert_eq!(params["is_local_file"], "true");
        assert_eq!(
            source_for(Path::new("song.flac")).unwrap().0,
            "ffmpeg_source"
        );
    }

    #[test]
    fn other_files_are_no_media() {
        let (kind, params) = source_for(Path::new("/tmp/notes.TXT")).unwrap();
        assert_eq!(kind, "text_ft2_source_v2");
        assert_eq!(params["text_file"], "/tmp/notes.TXT");
        assert_eq!(params["from_file"], "true");
        assert!(source_for(Path::new("notes.docx")).is_none());
        assert!(source_for(Path::new("archive")).is_none());
        assert!(source_for(Path::new("drawing.svg")).is_none());
    }

    #[test]
    fn names_do_not_repeat() {
        let taken = vec!["clip".to_string(), "clip 2".to_string()];
        assert_eq!(source_name(Path::new("/a/clip.mp4"), &taken), "clip 3");
        assert_eq!(source_name(Path::new("/a/new.mp4"), &taken), "new");
        assert_eq!(source_name(Path::new("/a/.mp4"), &[]), ".mp4");
    }
}
