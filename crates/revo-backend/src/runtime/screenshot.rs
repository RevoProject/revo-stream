//! Pictures of a scene in its full size, saved next to the recordings.

use std::path::{Path, PathBuf};

use super::preview::{self, CapturedPreviewFrame};

/// Takes the picture and returns the work of writing it, which takes too long
/// to be done while others wait. Without a scene it shows what viewers see.
pub fn take(
    runtime: &mut crate::ObsRuntime,
    scene: Option<&str>,
    record_path: &str,
) -> Result<impl FnOnce() -> Result<PathBuf, String> + Send + 'static, String> {
    if !runtime.initialized {
        return Err("OBS is not running".into());
    }
    let settings = crate::settings::core::settings_get()?;
    let recording = crate::settings::output_config::RecordingConfig {
        custom: None,
        ..crate::settings::output_config::RecordingConfig::from_settings(&settings)
    };
    let folder = super::replay::folder(Path::new(&recording.path(record_path)))?;
    let frame = preview::capture_full_size(runtime, scene)?;
    frame.validate()?;
    let stamp = crate::utils::time::local_record_stamp();
    Ok(move || write(&frame, &folder, &stamp))
}

fn write(frame: &CapturedPreviewFrame, folder: &Path, stamp: &str) -> Result<PathBuf, String> {
    let failed = |what: String| format!("the screenshot was not saved: {what}");
    std::fs::create_dir_all(folder).map_err(|e| failed(format!("{}: {e}", folder.display())))?;
    let image = image::RgbImage::from_raw(frame.width(), frame.height(), rgb(frame.pixels()))
        .ok_or_else(|| failed("the picture is incomplete".into()))?;
    // Several may be taken within a second.
    for number in 1..1000 {
        let name = match number {
            1 => format!("RevoScreenshot_{stamp}.png"),
            number => format!("RevoScreenshot_{stamp}_{number}.png"),
        };
        let path = folder.join(name);
        let file = match std::fs::File::create_new(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(failed(format!("{}: {error}", path.display()))),
        };
        let mut file = std::io::BufWriter::new(file);
        let written = image
            .write_to(&mut file, image::ImageFormat::Png)
            .map_err(|e| e.to_string())
            .and_then(|()| std::io::Write::flush(&mut file).map_err(|e| e.to_string()));
        if let Err(error) = written {
            let _ = std::fs::remove_file(&path);
            return Err(failed(error));
        }
        return Ok(path);
    }
    Err(failed("there are too many of this second".into()))
}

/// Without transparency: a scene lies on black.
fn rgb(bgra: &[u8]) -> Vec<u8> {
    bgra.chunks_exact(4)
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0]])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_keep_their_places_and_names_stay_free() {
        let folder = std::env::temp_dir().join(format!("revo-shot-{}", std::process::id()));
        let frame = CapturedPreviewFrame::new(2, 1, vec![1, 2, 3, 0, 4, 5, 6, 255]);
        let first = write(&frame, &folder, "now").unwrap();
        let second = write(&frame, &folder, "now").unwrap();
        assert_ne!(first, second);
        let read = image::load_from_memory(&std::fs::read(&second).unwrap()).unwrap();
        assert_eq!(read.to_rgb8().into_raw(), [3, 2, 1, 6, 5, 4]);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
