//! Takes over the data of an older version.
//!
//! Until 0.6.1 the data was kept under another application id. The window asks
//! what to do with it; the answer is written down, and the next engine process
//! carries it out before it reads anything, because OBS holds the files open
//! and cannot be started twice in one process.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use revo_core::service::DataMigration;
use serde::{Deserialize, Serialize};

use super::{core, secrets};
use crate::utils::fs::{app_data_dir, runtime_app_data_dir, OLD_APP_ID, STANDALONE_APP_ID};

const ANSWER_FILE: &str = "migration.json";
/// Copied again by the browser when it needs them.
const CACHES: [&str; 3] = ["Cache", "Code Cache", "GPUCache"];

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
enum Answer {
    /// Start without the old data.
    New,
    Planned {
        from: PathBuf,
    },
    Moved {
        from: PathBuf,
    },
}

static OUTCOME: Mutex<Option<Result<String, String>>> = Mutex::new(None);

fn answer_file() -> Result<PathBuf, String> {
    Ok(core::runtime_data_dir()?.with_file_name(ANSWER_FILE))
}

fn read_answer(file: &Path) -> Option<Answer> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

fn write_answer(file: &Path, answer: &Answer) -> Result<(), String> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let raw = serde_json::to_vec_pretty(answer).map_err(|e| e.to_string())?;
    crate::utils::atomic::write(file, raw).map_err(|e| format!("{}: {e}", file.display()))
}

/// The folder with scenes and profiles: `dir` itself, or `data` in it.
fn data_in(dir: &Path) -> Option<PathBuf> {
    [dir.join("data"), dir.to_path_buf()]
        .into_iter()
        .find(|dir| {
            dir.join("scenes/collection.json").is_file()
                || dir.join("conf/profile.json").is_file()
                || dir.join("profiles").is_dir()
        })
}

/// Next to where the data is kept now.
fn sibling(app_dir: &Path) -> Option<PathBuf> {
    (app_dir.file_name()? == STANDALONE_APP_ID).then(|| app_dir.with_file_name(OLD_APP_ID))
}

/// Data of an older version, if there is any.
pub fn offer() -> Option<DataMigration> {
    let beside = app_data_dir().and_then(|dir| sibling(dir));
    let found = beside
        .clone()
        .into_iter()
        .chain(crate::utils::fs::old_data_dirs())
        .find(|dir| data_in(dir).is_some())?;
    // Asked once, and only where that data was really in use.
    let unanswered = answer_file().is_ok_and(|file| !file.exists());
    let installed = matches!(runtime_app_data_dir(), Ok(Some(_)));
    Some(DataMigration {
        ask: installed && unanswered && Some(&found) == beside.as_ref(),
        from: found.to_string_lossy().into_owned(),
    })
}

pub fn decline() -> Result<String, String> {
    write_answer(&answer_file()?, &Answer::New)?;
    Ok("New configuration".into())
}

pub fn plan(from: &str) -> Result<String, String> {
    let from = Path::new(from);
    let data = check(from, &core::runtime_data_dir()?)?;
    write_answer(&answer_file()?, &Answer::Planned { from: data })?;
    Ok("Moving the data".into())
}

fn check(from: &Path, to: &Path) -> Result<PathBuf, String> {
    let data = data_in(from).ok_or_else(|| {
        format!(
            "{} holds no scenes or profiles of RevoStream",
            from.display()
        )
    })?;
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let (source, target) = (real(&data), real(to));
    if source.starts_with(&target) || target.starts_with(&source) {
        return Err("this folder is already in use".into());
    }
    Ok(data)
}

/// Carries out what the last process was told, before anything is read.
pub fn run_planned() {
    let Ok(file) = answer_file() else { return };
    let Some(Answer::Planned { from }) = read_answer(&file) else {
        return;
    };
    let result = run(&from, &file);
    match &result {
        Ok(text) => eprintln!("[migration] {text}"),
        Err(error) => {
            eprintln!("[migration] {error}");
            // Not at every start; the settings offer it again.
            let _ = write_answer(&file, &Answer::New);
        }
    }
    *OUTCOME.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
}

/// What [`run_planned`] did, once.
pub fn take_outcome() -> Option<Result<String, String>> {
    OUTCOME.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn run(from: &Path, file: &Path) -> Result<String, String> {
    let to = core::runtime_data_dir()?;
    let failed = |error: String| format!("the data was not moved: {error}");
    replace(from, &to).map_err(failed)?;
    write_answer(file, &Answer::Moved { from: from.into() }).map_err(failed)?;
    // A development build keeps the active profile beside its OBS files.
    let copied = to.join("conf/profile.json");
    let active = core::resolve_root_dir(None).and_then(|root| core::settings_path(&root));
    if let Ok(active) = active.as_ref().map(PathBuf::as_path) {
        if active != copied && copied.is_file() {
            let _ = crate::utils::atomic::preserve(active, "before-migration");
            let raw = std::fs::read(&copied).map_err(|e| failed(e.to_string()))?;
            crate::utils::atomic::write(active, raw).map_err(|e| failed(e.to_string()))?;
        }
    }
    let secrets = secrets::copy(from, &to, &profile_names(&to));
    Ok(match secrets {
        Ok(()) => "The data was moved. The old folder stays as a backup".into(),
        Err(error) => format!(
            "The data was moved, but not the stream key ({error}). Enter it again in the settings"
        ),
    })
}

/// Puts a copy of `from` in the place of `to`, which is kept beside it.
/// Nothing changes unless the whole copy succeeds.
fn replace(from: &Path, to: &Path) -> Result<(), String> {
    let incoming = to.with_file_name("data-incoming");
    let error = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
    if incoming.exists() {
        // Left by a copy that was interrupted.
        std::fs::remove_dir_all(&incoming).map_err(|e| error(&incoming, e))?;
    }
    let copied = copy_dir(from, &incoming, 0)
        .map_err(|e| error(from, e))
        .and_then(|()| move_paths(&incoming, from, to));
    if let Err(error) = copied {
        let _ = std::fs::remove_dir_all(&incoming);
        return Err(error);
    }
    let kept = (1..)
        .map(|number| to.with_file_name(format!("data-before-migration-{number}")))
        .find(|path| !path.exists());
    let kept = kept.filter(|_| to.exists());
    if let Some(kept) = &kept {
        std::fs::rename(to, kept).map_err(|e| error(to, e))?;
    }
    std::fs::rename(&incoming, to).map_err(|e| {
        if let Some(kept) = &kept {
            let _ = std::fs::rename(kept, to);
        }
        error(to, e)
    })
}

fn copy_dir(from: &Path, to: &Path, depth: usize) -> std::io::Result<()> {
    if depth > 32 {
        return Err(std::io::Error::other("too many folders within folders"));
    }
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (path, name) = (entry.path(), entry.file_name());
        let linked = entry.file_type()?.is_symlink();
        let Ok(kind) = std::fs::metadata(&path) else {
            continue; // a link to nothing
        };
        if kind.is_dir() {
            if !linked && !CACHES.iter().any(|cache| name == *cache) {
                copy_dir(&path, &to.join(name), depth + 1)?;
            }
        // Passwords are taken over one by one.
        } else if kind.is_file() && !(depth == 0 && name == "secrets.json") {
            std::fs::copy(&path, to.join(name))?;
        }
    }
    Ok(())
}

/// Files kept with the data, such as pictures of templates, are found again.
fn move_paths(dir: &Path, from: &Path, to: &Path) -> Result<(), String> {
    let slashes = |path: &Path| path.to_string_lossy().replace('\\', "/");
    let (old, new) = (slashes(from), slashes(to));
    let mut waiting = vec![dir.to_path_buf()];
    while let Some(dir) = waiting.pop() {
        for entry in std::fs::read_dir(&dir)
            .map_err(|e| e.to_string())?
            .flatten()
        {
            let path = entry.path();
            if path.is_dir() {
                waiting.push(path);
                continue;
            }
            if path.extension().is_none_or(|kind| kind != "json") {
                continue;
            }
            let Ok(raw) = std::fs::read(&path) else {
                continue;
            };
            let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&raw) else {
                continue; // reading it later keeps a copy and reports it
            };
            if move_strings(&mut value, &old, &new) {
                let raw = serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?;
                crate::utils::atomic::write(&path, raw).map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}

fn move_strings(value: &mut serde_json::Value, old: &str, new: &str) -> bool {
    use serde_json::Value;
    match value {
        Value::String(text) => {
            let path = text.replace('\\', "/");
            let Some(rest) = path.strip_prefix(old) else {
                return false;
            };
            if !rest.is_empty() && !rest.starts_with('/') {
                return false;
            }
            *text = format!("{new}{rest}");
            true
        }
        // Not `any`, which would stop at the first.
        Value::Array(list) => list
            .iter_mut()
            .fold(false, |moved, value| move_strings(value, old, new) | moved),
        Value::Object(map) => map
            .values_mut()
            .fold(false, |moved, value| move_strings(value, old, new) | moved),
        _ => false,
    }
}

/// Every name a password may be stored under.
fn profile_names(data: &Path) -> Vec<String> {
    let mut names = vec!["default".to_string()];
    let mut files = vec![data.join("conf/profile.json")];
    for entry in std::fs::read_dir(data.join("profiles"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let path = entry.path();
        if let Some(name) = path.file_stem() {
            names.push(name.to_string_lossy().into_owned());
        }
        files.push(match path.is_dir() {
            true => path.join("profile.json"),
            false => path,
        });
    }
    for file in files {
        let profile = std::fs::read(file).ok();
        let profile =
            profile.and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok());
        let name = profile.and_then(|profile| Some(profile["active_profile"].as_str()?.to_owned()));
        names.extend(name);
    }
    names.sort();
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp() -> Temp {
        let dir = std::env::temp_dir().join(format!("revo-move-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }

    fn write(path: PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn old_data_takes_the_place_of_the_new_which_is_kept() {
        let temp = temp();
        let (old, new) = (temp.0.join("old/data"), temp.0.join("new/data"));
        let picture = old.join("templates/a.png");
        write(picture.clone(), "picture");
        write(old.join("secrets.json"), "{}");
        write(old.join("conf/obs-browser/Cache/x"), "cache");
        write(
            old.join("profiles/Gaming/profile.json"),
            r#"{"active_profile":"Gaming!"}"#,
        );
        let scenes =
            serde_json::json!({"a": [picture, "/elsewhere/b.png", format!("{}x", old.display())]});
        write(old.join("scenes/collection.json"), &scenes.to_string());
        write(new.join("scenes/collection.json"), "new");

        let data = check(&temp.0.join("old"), &new).unwrap();
        assert_eq!(data, old);
        replace(&data, &new).unwrap();

        let read = |path: PathBuf| std::fs::read_to_string(path).unwrap();
        let moved: serde_json::Value =
            serde_json::from_str(&read(new.join("scenes/collection.json"))).unwrap();
        let expected = new
            .join("templates/a.png")
            .to_string_lossy()
            .replace('\\', "/");
        assert_eq!(moved["a"][0], expected);
        assert_eq!(moved["a"][1], "/elsewhere/b.png");
        assert_eq!(moved["a"][2], format!("{}x", old.display()));
        assert_eq!(read(new.join("templates/a.png")), "picture");
        assert!(!new.join("secrets.json").exists());
        assert!(!new.join("conf/obs-browser/Cache").exists());
        let kept = new.with_file_name("data-before-migration-1");
        assert_eq!(read(kept.join("scenes/collection.json")), "new");
        assert!(old.join("secrets.json").exists(), "the old folder stays");
        assert_eq!(profile_names(&new), ["Gaming", "Gaming!", "default"]);
    }

    #[test]
    fn folders_without_data_or_in_use_are_refused() {
        let temp = temp();
        let new = temp.0.join("data");
        write(new.join("scenes/collection.json"), "{}");
        assert!(check(&temp.0.join("nothing"), &new).is_err());
        assert!(check(&new, &new).unwrap_err().contains("in use"));
        assert!(check(&temp.0, &new).unwrap_err().contains("in use"));
        // A failed copy leaves everything as it was.
        assert!(replace(&temp.0.join("nothing"), &new).is_err());
        assert!(new.join("scenes/collection.json").is_file());
        assert!(!temp.0.join("data-incoming").exists());
    }

    #[test]
    fn answers_are_remembered() {
        let temp = temp();
        let file = temp.0.join("deep/migration.json");
        assert_eq!(read_answer(&file), None);
        for answer in [
            Answer::New,
            Answer::Planned {
                from: "/old".into(),
            },
        ] {
            write_answer(&file, &answer).unwrap();
            assert_eq!(read_answer(&file), Some(answer));
        }
    }

    #[test]
    fn only_the_standard_place_has_an_old_one_beside_it() {
        let beside = sibling(&Path::new("/home/a").join(STANDALONE_APP_ID)).unwrap();
        assert_eq!(beside, Path::new("/home/a").join(OLD_APP_ID));
        assert_eq!(sibling(Path::new("/home/a/custom")), None);
    }
}
