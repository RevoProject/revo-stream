//! `.revotemplate` files: a template, its assets, and its description, packed
//! and encrypted.
//!
//! Layout: magic, flags, key derivation costs, salt, nonce, then an archive
//! sealed with XChaCha20-Poly1305 that also authenticates everything before it.
//! With a password the key comes from Argon2id. Without one it comes from a
//! constant everybody can read in this file: that keeps the content from being
//! looked into or damaged by accident, and protects nothing else.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    XChaCha20Poly1305, XNonce,
};
use revo_core::template::{source_filters, source_type, Template};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const EXTENSION: &str = "revotemplate";

const MAGIC: &[u8; 8] = b"REVOTPL1";
const HEADER_BYTES: usize = MAGIC.len() + 1 + 4 + 4 + 16 + 24;
const WITH_PASSWORD: u8 = 1;
const MEMORY_KIB: u32 = 64 * 1024;
const PASSES: u32 = 3;
/// Costs a file may ask for; a hostile one would exhaust the machine.
const MAX_MEMORY_KIB: u32 = 256 * 1024;
const MAX_PASSES: u32 = 10;
const BUILT_IN_KEY: &[u8] = b"RevoStream template without a password, version 1";

/// What a template may hold, unpacked.
const MAX_BYTES: u64 = 512 * 1024 * 1024;
const MAX_FILES: usize = 2000;
const MAX_TEXT_BYTES: u64 = 32 * 1024 * 1024;

/// Stand for a file, or a folder of files, of the template.
const ASSET: &str = "revo-asset:";
const ASSET_FOLDER: &str = "revo-asset-folder:";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Info {
    pub name: String,
    pub author: String,
    pub description: String,
}

/// Files that go into a template.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Assets {
    /// Name in the archive, and where the file is.
    pub files: Vec<(String, PathBuf)>,
    pub bytes: u64,
}

/// A template that was read. The assets are still packed.
#[derive(Clone)]
pub struct Opened {
    pub info: Info,
    pub template: Template,
    archive: Vec<u8>,
    pub files: usize,
    pub bytes: u64,
}

/// Calls `change` with every text in the settings of every source.
fn each_text(template: &mut Template, change: &mut impl FnMut(&mut String)) {
    fn walk(value: &mut serde_json::Value, change: &mut impl FnMut(&mut String)) {
        match value {
            serde_json::Value::String(text) => change(text),
            serde_json::Value::Array(list) => list.iter_mut().for_each(|v| walk(v, change)),
            serde_json::Value::Object(map) => map.values_mut().for_each(|v| walk(v, change)),
            _ => {}
        }
    }
    for source in template.sources.values_mut() {
        if let Some(settings) = source.get_mut("settings") {
            walk(settings, change);
        }
        let filters = source.get_mut("filters").and_then(|f| f.as_array_mut());
        for filter in filters.into_iter().flatten() {
            if let Some(settings) = filter.get_mut("settings") {
                walk(settings, change);
            }
        }
    }
}

fn safe_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| match c {
            c if c.is_ascii_alphanumeric() || "-_.".contains(c) => c,
            _ => '_',
        })
        .collect();
    let name = name.trim_start_matches('.');
    // The end has the extension.
    let name = &name[name.len().saturating_sub(64)..];
    match name.trim_start_matches('.') {
        "" => "file".to_string(),
        name => name.to_string(),
    }
}

/// A path on some computer, as opposed to a device or an address.
fn is_local_path(text: &str) -> bool {
    let bytes = text.as_bytes();
    let drive = bytes.len() > 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    // Not "/join" in a chat text, nor a comment in a style sheet.
    let unix = text.starts_with('/')
        && text[1..].contains('/')
        && !["/dev/", "/*", "//"]
            .iter()
            .any(|other| text.starts_with(other))
        && !text.contains('\n');
    let share = text.starts_with("\\\\") && !text.starts_with("\\\\?\\");
    drive || unix || share || text.starts_with("~/") || text.starts_with("file:")
}

/// Finds the files the template uses and refers to them by their place in the
/// archive instead.
pub fn collect_assets(template: &mut Template) -> Result<Assets, String> {
    let mut assets = Assets::default();
    let mut known: BTreeMap<String, String> = BTreeMap::new();
    each_text(template, &mut |text| {
        let plain = text.strip_prefix("file://").unwrap_or(text).to_string();
        if !is_local_path(&plain) || ["/proc/", "/sys/"].iter().any(|p| plain.starts_with(p)) {
            return;
        }
        if let Some(reference) = known.get(&plain) {
            *text = reference.clone();
            return;
        }
        let path = Path::new(&plain);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let name = format!("{:04}-{}", known.len(), safe_name(&name));
        let mut add = |name: String, path: PathBuf| {
            assets.bytes += std::fs::metadata(&path).map_or(0, |meta| meta.len());
            assets.files.push((name, path));
        };
        let reference = if path.is_file() {
            add(name.clone(), path.to_path_buf());
            format!("{ASSET}{name}")
        } else if path.is_dir() {
            // Only the files in it: a folder of images, not a disk.
            let entries = std::fs::read_dir(path).into_iter().flatten().flatten();
            let mut files: Vec<PathBuf> = entries
                .map(|entry| entry.path())
                .filter(|path| path.is_file())
                .collect();
            files.sort();
            for (index, file) in files.into_iter().enumerate() {
                let own = file.file_name().unwrap_or_default().to_string_lossy();
                add(format!("{name}/{index:04}-{}", safe_name(&own)), file);
            }
            format!("{ASSET_FOLDER}{name}")
        } else {
            return;
        };
        known.insert(plain, reference.clone());
        *text = reference;
    });
    if assets.bytes > MAX_BYTES || assets.files.len() > MAX_FILES {
        return Err(format!(
            "the files it uses are too large for a template ({} MiB in {} files; at most {} MiB \
             in {MAX_FILES})",
            assets.bytes / (1024 * 1024),
            assets.files.len(),
            MAX_BYTES / (1024 * 1024)
        ));
    }
    Ok(assets)
}

fn key(
    header: &[u8],
    password: Option<&str>,
    memory_kib: u32,
    passes: u32,
) -> Result<[u8; 32], String> {
    let salt = &header[HEADER_BYTES - 40..HEADER_BYTES - 24];
    let mut key = [0; 32];
    match password {
        Some(password) => {
            let costs = argon2::Params::new(memory_kib, passes, 1, Some(32))
                .map_err(|_| "the template is damaged".to_string())?;
            argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, costs)
                .hash_password_into(password.as_bytes(), salt, &mut key)
                .map_err(|error| format!("the password cannot be used: {error}"))?;
        }
        None => {
            let mut hash = Sha256::new();
            hash.update(BUILT_IN_KEY);
            hash.update(salt);
            key.copy_from_slice(&hash.finalize());
        }
    }
    Ok(key)
}

fn seal(archive: &[u8], password: Option<&str>) -> Result<Vec<u8>, String> {
    let mut random = [0; 40];
    getrandom::fill(&mut random).map_err(|error| format!("no random numbers: {error}"))?;
    let mut file = Vec::with_capacity(HEADER_BYTES + archive.len() + 16);
    file.extend_from_slice(MAGIC);
    file.push(if password.is_some() { WITH_PASSWORD } else { 0 });
    file.extend_from_slice(&MEMORY_KIB.to_le_bytes());
    file.extend_from_slice(&PASSES.to_le_bytes());
    file.extend_from_slice(&random);
    let key = key(&file, password, MEMORY_KIB, PASSES)?;
    let payload = Payload {
        msg: archive,
        aad: &file,
    };
    let sealed = XChaCha20Poly1305::new((&key).into())
        .encrypt(XNonce::from_slice(&random[16..]), payload)
        .map_err(|_| "the template could not be encrypted".to_string())?;
    file.extend_from_slice(&sealed);
    Ok(file)
}

fn header(file: &[u8]) -> Result<&[u8], String> {
    match file.get(..HEADER_BYTES) {
        Some(header) if header.starts_with(MAGIC) => Ok(header),
        _ => Err("this is not a RevoStream template".to_string()),
    }
}

fn unseal(file: &[u8], password: Option<&str>) -> Result<Vec<u8>, String> {
    let header = header(file)?;
    let number = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().unwrap_or_default());
    let (memory_kib, passes) = (number(9), number(13));
    if memory_kib > MAX_MEMORY_KIB || passes > MAX_PASSES {
        return Err("the template asks for too much memory or time".into());
    }
    let wants_password = header[8] == WITH_PASSWORD;
    let password = password.filter(|_| wants_password);
    if wants_password && password.is_none() {
        return Err("the template needs its password".into());
    }
    let key = key(header, password, memory_kib, passes)?;
    let payload = Payload {
        msg: &file[HEADER_BYTES..],
        aad: header,
    };
    XChaCha20Poly1305::new((&key).into())
        .decrypt(XNonce::from_slice(&header[HEADER_BYTES - 24..]), payload)
        .map_err(|_| match wants_password {
            true => "the password is wrong or the template is damaged".to_string(),
            false => "the template is damaged".to_string(),
        })
}

/// Writes a template. Blocking; background threads only.
pub fn write(
    path: &Path,
    info: &Info,
    mut template: Template,
    password: Option<&str>,
) -> Result<Assets, String> {
    let assets = collect_assets(&mut template)?;
    let failed = |error: std::io::Error| format!("the template cannot be written: {error}");
    let packed = |error: zip::result::ZipError| format!("the template cannot be packed: {error}");
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let deflated = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let texts = [
        ("info.json", serde_json::to_vec(info)),
        ("template.json", serde_json::to_vec(&template)),
    ];
    for (name, text) in texts {
        let text = text.map_err(|error| format!("the template cannot be packed: {error}"))?;
        archive.start_file(name, deflated).map_err(packed)?;
        archive.write_all(&text).map_err(failed)?;
    }
    for (name, source) in &assets.files {
        let data = std::fs::read(source)
            .map_err(|error| format!("{} cannot be read: {error}", source.display()))?;
        archive
            .start_file(format!("assets/{name}"), deflated)
            .map_err(packed)?;
        archive.write_all(&data).map_err(failed)?;
    }
    let archive = archive.finish().map_err(packed)?.into_inner();
    let file = seal(&archive, password.filter(|password| !password.is_empty()))?;
    // Never half a template under the final name.
    let partial = path.with_extension("revotemplate.part");
    let written = std::fs::write(&partial, file).and_then(|()| std::fs::rename(&partial, path));
    if let Err(error) = written {
        let _ = std::fs::remove_file(&partial);
        return Err(failed(error));
    }
    Ok(assets)
}

/// Whether the template can only be read with a password.
pub fn needs_password(path: &Path) -> Result<bool, String> {
    let mut start = [0; HEADER_BYTES];
    let mut file = open(path)?;
    let read = file.read(&mut start).unwrap_or(0);
    Ok(header(&start[..read])?[8] == WITH_PASSWORD)
}

fn open(path: &Path) -> Result<std::fs::File, String> {
    std::fs::File::open(path)
        .map_err(|error| format!("{} cannot be opened: {error}", path.display()))
}

/// Reads a template. Blocking; background threads only.
pub fn read(path: &Path, password: Option<&str>) -> Result<Opened, String> {
    let mut file = Vec::new();
    let limit = MAX_BYTES + MAX_TEXT_BYTES;
    open(path)?
        .take(limit + 1)
        .read_to_end(&mut file)
        .map_err(|error| format!("the template cannot be read: {error}"))?;
    if file.len() as u64 > limit {
        return Err("the template is too large".into());
    }
    let archive = unseal(&file, password)?;
    drop(file);
    let mut zip = unpacker(&archive)?;
    let info: Info = read_text(&mut zip, "info.json")?;
    let template: Template = read_text(&mut zip, "template.json")?;
    template.check()?;
    let (mut files, mut bytes) = (0, 0u64);
    for index in 0..zip.len() {
        let entry = zip.by_index_raw(index).map_err(|_| damaged())?;
        if entry.is_file() {
            files += 1;
            bytes = bytes.saturating_add(entry.size());
        }
    }
    if files > MAX_FILES + 2 || bytes > limit {
        return Err("the template is too large".into());
    }
    drop(zip);
    Ok(Opened {
        info,
        template,
        archive,
        files: files.saturating_sub(2),
        bytes,
    })
}

fn damaged() -> String {
    "the template is damaged".to_string()
}

type Unpacker<'a> = zip::ZipArchive<Cursor<&'a [u8]>>;

fn unpacker(archive: &[u8]) -> Result<Unpacker<'_>, String> {
    zip::ZipArchive::new(Cursor::new(archive)).map_err(|_| damaged())
}

fn read_text<T: serde::de::DeserializeOwned>(
    zip: &mut Unpacker<'_>,
    name: &str,
) -> Result<T, String> {
    let entry = zip.by_name(name).map_err(|_| damaged())?;
    let mut text = Vec::new();
    entry
        .take(MAX_TEXT_BYTES)
        .read_to_end(&mut text)
        .map_err(|_| damaged())?;
    serde_json::from_slice(&text).map_err(|_| damaged())
}

impl Opened {
    /// Types the template uses, by id.
    pub fn types(&self) -> Vec<String> {
        let mut types: Vec<String> = Vec::new();
        for source in self.template.sources.values() {
            types.push(source_type(source).to_string());
            let filters = source_filters(source);
            types.extend(filters.iter().map(|filter| source_type(filter).to_string()));
        }
        types.sort();
        types.dedup();
        types
    }

    /// Reduces the template to the chosen items and puts their files into a
    /// folder of their own below `directory`. Paths that mean something only on
    /// the computer the template comes from are emptied.
    pub fn unpack(
        &self,
        chosen: &[(usize, usize)],
        has_type: impl Fn(&str) -> bool,
        directory: &Path,
    ) -> Result<Template, String> {
        let mut template = self.template.clone();
        template.select(chosen, has_type);
        let mut random = [0; 4];
        getrandom::fill(&mut random).map_err(|error| format!("no random numbers: {error}"))?;
        let folder = directory.join(format!(
            "{}-{:08x}",
            safe_name(&self.info.name),
            u32::from_le_bytes(random)
        ));
        let mut zip = unpacker(&self.archive)?;
        let mut left = MAX_BYTES;
        let mut problem = None;
        let mut unpacked = Vec::new();
        each_text(&mut template, &mut |text| {
            let single = text.strip_prefix(ASSET).map(str::to_string);
            let several = text.strip_prefix(ASSET_FOLDER).map(str::to_string);
            let is_folder = several.is_some();
            let Some(name) = single.or(several) else {
                if is_local_path(text) {
                    text.clear();
                }
                return;
            };
            let target = folder.join(safe_name(&name));
            *text = target.to_string_lossy().into_owned();
            if unpacked.contains(&target) || problem.is_some() {
                return;
            }
            unpacked.push(target.clone());
            let result = match is_folder {
                false => unpack_file(&mut zip, &format!("assets/{name}"), &target, &mut left),
                true => unpack_folder(&mut zip, &format!("assets/{name}/"), &target, &mut left),
            };
            problem = result.err();
        });
        match problem {
            Some(problem) => {
                let _ = std::fs::remove_dir_all(&folder);
                Err(problem)
            }
            None => Ok(template),
        }
    }
}

fn unpack_folder(
    zip: &mut Unpacker<'_>,
    prefix: &str,
    target: &Path,
    left: &mut u64,
) -> Result<(), String> {
    let names: Vec<String> = (0..zip.len())
        .filter_map(|index| Some(zip.name_for_index(index)?.ok()?.into_owned()))
        .filter(|name| name.starts_with(prefix))
        .collect();
    std::fs::create_dir_all(target)
        .map_err(|error| format!("the files of the template cannot be stored: {error}"))?;
    for name in names {
        let file = target.join(safe_name(&name[prefix.len()..]));
        unpack_file(zip, &name, &file, left)?;
    }
    Ok(())
}

fn unpack_file(
    zip: &mut Unpacker<'_>,
    name: &str,
    target: &Path,
    left: &mut u64,
) -> Result<(), String> {
    let failed =
        |error: std::io::Error| format!("the files of the template cannot be stored: {error}");
    let entry = zip
        .by_name(name)
        .map_err(|_| format!("the template lacks its file '{name}'"))?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(failed)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(failed)?;
    // The size the archive states says nothing.
    let written = std::io::copy(&mut entry.take(*left + 1), &mut file).map_err(failed)?;
    *left = left
        .checked_sub(written)
        .ok_or("the files of the template are too large")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use revo_core::template::{TemplateItem, TemplateScene, TEMPLATE_FORMAT};
    use serde_json::json;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("revo-tpl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("slides")).unwrap();
        std::fs::write(dir.join("logo ż.png"), b"picture").unwrap();
        std::fs::write(dir.join("slides/b.png"), b"two").unwrap();
        std::fs::write(dir.join("slides/a.png"), b"one").unwrap();
        dir
    }

    fn template(dir: &Path) -> Template {
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
        Template {
            format: TEMPLATE_FORMAT,
            canvas: (1920, 1080),
            scenes: vec![TemplateScene {
                name: "Intro".into(),
                items: ["logo", "show"]
                    .map(|source| TemplateItem {
                        source: source.into(),
                        ..Default::default()
                    })
                    .into(),
            }],
            sources: [
                (
                    "logo".to_string(),
                    json!({"id": "image_source", "settings": {"file": path("logo ż.png")},
                        "filters": [{"id": "mask", "settings": {"image": path("logo ż.png")}}]}),
                ),
                (
                    "show".to_string(),
                    json!({"id": "slideshow", "settings": {"device": "/dev/video0",
                        "gone": "/home/somebody/secret.txt",
                        "files": [{"value": path("slides")}]}}),
                ),
            ]
            .into(),
            types: Vec::new(),
        }
    }

    #[test]
    fn a_template_comes_back_with_its_files() {
        let dir = folder("round");
        let file = dir.join("t.revotemplate");
        let info = Info {
            name: "Mój / szablon".into(),
            ..Default::default()
        };
        let assets = write(&file, &info, template(&dir), None).unwrap();
        assert_eq!(assets.files.len(), 3, "a file used twice is packed once");
        assert!(!needs_password(&file).unwrap());
        let sealed = std::fs::read(&file).unwrap();
        for plain in ["picture", "image_source", "slideshow", "szablon"] {
            let found = sealed
                .windows(plain.len())
                .any(|part| part == plain.as_bytes());
            assert!(!found, "'{plain}' can be read in the file");
        }

        let opened = read(&file, None).unwrap();
        assert_eq!(opened.info, info);
        assert_eq!(opened.files, 3);
        assert_eq!(opened.types(), ["image_source", "mask", "slideshow"]);
        let all = [(0, 0), (0, 1)];
        let template = opened.unpack(&all, |_| true, &dir.join("out")).unwrap();
        let text = |pointer: &str| {
            let sources = serde_json::to_value(&template.sources).unwrap();
            sources
                .pointer(pointer)
                .unwrap()
                .as_str()
                .unwrap()
                .to_string()
        };
        let logo = text("/logo/settings/file");
        assert_eq!(std::fs::read(&logo).unwrap(), b"picture");
        assert_eq!(text("/logo/filters/0/settings/image"), logo);
        assert!(Path::new(&logo).starts_with(dir.join("out")));
        assert_eq!(text("/show/settings/device"), "/dev/video0");
        assert_eq!(text("/show/settings/gone"), "", "a foreign path");
        let slides = std::fs::read_dir(text("/show/settings/files/0/value")).unwrap();
        assert_eq!(slides.count(), 2);

        // Only what was chosen is stored.
        let out = dir.join("some");
        let some = opened.unpack(&[(0, 0)], |id| id != "mask", &out).unwrap();
        assert_eq!(some.sources.len(), 1);
        assert!(source_filters(&some.sources["logo"]).is_empty());
        let folder = std::fs::read_dir(&out).unwrap().next().unwrap().unwrap();
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn passwords_and_damage_are_noticed() {
        let dir = folder("secret");
        let file = dir.join("t.revotemplate");
        let secret = Some("zażółć");
        write(&file, &Info::default(), template(&dir), secret).unwrap();
        assert!(needs_password(&file).unwrap());
        assert!(read(&file, None).err().unwrap().contains("password"));
        assert!(read(&file, Some("other")).err().unwrap().contains("wrong"));
        assert!(read(&file, secret).is_ok());

        let good = std::fs::read(&file).unwrap();
        for at in [8, 20, HEADER_BYTES + 3, good.len() - 1] {
            let mut bad = good.clone();
            bad[at] ^= 1;
            std::fs::write(&file, bad).unwrap();
            assert!(read(&file, secret).is_err(), "byte {at}");
        }
        let mut greedy = good.clone();
        greedy[9..13].copy_from_slice(&u32::MAX.to_le_bytes());
        std::fs::write(&file, greedy).unwrap();
        assert!(read(&file, secret).err().unwrap().contains("too much"));
        for junk in [&b""[..], b"REVOTPL1", b"PK\x03\x04 something else entirely"] {
            std::fs::write(&file, junk).unwrap();
            assert!(needs_password(&file).is_err());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hostile_names_stay_inside_the_folder() {
        for name in ["../../x", "/etc/passwd", "..", "", "a\\..\\b", ".bashrc"] {
            let safe = safe_name(name);
            assert!(
                !safe.contains(['/', '\\']) && !safe.starts_with('.'),
                "{safe}"
            );
            assert!(!safe.is_empty());
        }
        for path in ["C:\\a", "/home/a", "\\\\server\\a", "~/a", "file:///a"] {
            assert!(is_local_path(path), "{path}");
        }
        for other in [
            "https://a/b",
            "/dev/video0",
            "left",
            "#fff",
            "c:a",
            "",
            "/join",
            "/* a */",
            "/a/b\nc",
        ] {
            assert!(!is_local_path(other), "{other}");
        }
    }
}
