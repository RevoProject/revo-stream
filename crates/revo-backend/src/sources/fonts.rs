//! The font families installed on the machine.
//!
//! Linux asks fontconfig. Where that is not there, and on Windows and macOS,
//! the font folders are read and the family is taken from the `name` table of
//! every TrueType/OpenType file.

use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub fn list_system_fonts() -> Result<Vec<crate::SourceTypeItem>, String> {
    let mut families = fontconfig_families();
    if families.is_empty() {
        families = scanned_families(&font_directories());
    }
    let mut seen = HashSet::new();
    families.retain(|family| seen.insert(family.clone()));
    families.sort_by_key(|family| family.to_lowercase());
    Ok(families
        .into_iter()
        .map(|family| crate::SourceTypeItem {
            id: family.clone(),
            label: family,
            audio_capable: false,
            plugin: String::new(),
        })
        .collect())
}

/// `fc-list` prints one line per face, with the family of each. Bitmap fonts
/// are left out: libobs draws them in one size, whatever is asked for.
fn fontconfig_families() -> Vec<String> {
    let Ok(output) = std::process::Command::new("fc-list")
        .args([":outline=true", "--format=%{family}\n"])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim())
        // One face can list several names (`Arial,Arial Narrow`); the first is
        // the one text sources are asked for.
        .filter_map(|line| line.split(',').next())
        .filter(|family| !family.is_empty())
        .map(str::to_string)
        .collect()
}

fn font_directories() -> Vec<PathBuf> {
    let mut directories = Vec::new();
    let from_env = |name: &str| std::env::var_os(name).map(PathBuf::from);
    if cfg!(windows) {
        let windows = from_env("WINDIR")
            .or_else(|| from_env("SystemRoot"))
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        directories.push(windows.join("Fonts"));
        if let Some(local) = from_env("LOCALAPPDATA") {
            directories.push(local.join("Microsoft").join("Windows").join("Fonts"));
        }
    } else if cfg!(target_os = "macos") {
        directories.push(PathBuf::from("/System/Library/Fonts"));
        directories.push(PathBuf::from("/Library/Fonts"));
        if let Some(home) = from_env("HOME") {
            directories.push(home.join("Library").join("Fonts"));
        }
    } else {
        directories.push(PathBuf::from("/usr/share/fonts"));
        directories.push(PathBuf::from("/usr/local/share/fonts"));
        if let Some(home) = from_env("HOME") {
            directories.push(home.join(".local").join("share").join("fonts"));
            directories.push(home.join(".fonts"));
        }
    }
    directories
}

fn scanned_families(directories: &[PathBuf]) -> Vec<String> {
    let mut families = Vec::new();
    let mut pending: Vec<PathBuf> = directories.to_vec();
    // Bounded: a link loop or a huge tree must not hang the engine.
    let mut visited = 0usize;
    while let Some(path) = pending.pop() {
        visited += 1;
        if visited > 50_000 {
            break;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&path) {
                pending.extend(entries.flatten().map(|entry| entry.path()));
            }
        } else if is_font_file(&path) {
            if let Ok(mut file) = File::open(&path) {
                families.extend(font_families(&mut file));
            }
        }
    }
    families
}

fn is_font_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["ttf", "otf", "ttc", "otc"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

fn be16(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?) as usize)
}

fn be32(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as u64)
}

fn read_at<R: Read + Seek>(reader: &mut R, at: u64, length: usize) -> Option<Vec<u8>> {
    reader.seek(SeekFrom::Start(at)).ok()?;
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

/// The family of every font in a TrueType/OpenType file or collection.
fn font_families<R: Read + Seek>(reader: &mut R) -> Vec<String> {
    let Some(head) = read_at(reader, 0, 12) else {
        return Vec::new();
    };
    let offsets: Vec<u64> = if &head[..4] == b"ttcf" {
        let count = be32(&head, 8).unwrap_or(0).min(256);
        let Some(list) = read_at(reader, 12, count as usize * 4) else {
            return Vec::new();
        };
        (0..count as usize)
            .filter_map(|index| be32(&list, index * 4))
            .collect()
    } else {
        vec![0]
    };
    offsets
        .into_iter()
        .filter_map(|offset| font_family(reader, offset))
        .collect()
}

fn font_family<R: Read + Seek>(reader: &mut R, font: u64) -> Option<String> {
    let header = read_at(reader, font, 12)?;
    let tables = be16(&header, 4)?;
    let directory = read_at(reader, font + 12, tables * 16)?;
    // Without outlines it is a bitmap font, such as those of emoji.
    let outlines: [&[u8]; 3] = [b"glyf", b"CFF ", b"CFF2"];
    if !directory
        .chunks_exact(16)
        .any(|record| outlines.contains(&&record[..4]))
    {
        return None;
    }
    let (offset, length) = (0..tables).find_map(|index| {
        let record = index * 16;
        (directory.get(record..record + 4)? == b"name")
            .then(|| {
                Some((
                    be32(&directory, record + 8)?,
                    be32(&directory, record + 12)? as usize,
                ))
            })
            .flatten()
    })?;
    // A name table is a few kilobytes; anything bigger is not one.
    let table = read_at(reader, offset, length.min(1 << 20))?;
    family_from_name_table(&table)
}

/// Prefers the typographic family (id 16) over the legacy one (id 1), and
/// Windows English over any other Windows language over Macintosh Roman.
fn family_from_name_table(table: &[u8]) -> Option<String> {
    let count = be16(table, 2)?;
    let strings = be16(table, 4)?;
    let mut best: Option<(u32, String)> = None;
    for index in 0..count {
        let record = 6 + index * 12;
        let platform = be16(table, record)?;
        let language = be16(table, record + 4)?;
        let name_id = be16(table, record + 6)?;
        let length = be16(table, record + 8)?;
        let offset = be16(table, record + 10)?;
        if name_id != 1 && name_id != 16 {
            continue;
        }
        let Some(raw) = table.get(strings + offset..strings + offset + length) else {
            continue;
        };
        let (text, rank) = match platform {
            3 | 0 => {
                let units: Vec<u16> = raw
                    .chunks_exact(2)
                    .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                    .collect();
                (
                    String::from_utf16_lossy(&units),
                    if language == 0x409 { 2 } else { 1 },
                )
            }
            1 => (raw.iter().map(|&byte| byte as char).collect(), 0),
            _ => continue,
        };
        let text = text.trim().to_string();
        if text.is_empty() {
            continue;
        }
        let score = (if name_id == 16 { 10 } else { 0 }) + rank;
        if best.as_ref().is_none_or(|(held, _)| score > *held) {
            best = Some((score, text));
        }
    }
    best.map(|(_, family)| family)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A font file that holds only a name table with the given records
    /// `(platform, language, name id, text)`.
    fn font_with_names(names: &[(u16, u16, u16, &str)]) -> Vec<u8> {
        let mut strings = Vec::new();
        let mut records = Vec::new();
        for (platform, language, id, text) in names {
            let bytes: Vec<u8> = if *platform == 3 {
                text.encode_utf16()
                    .flat_map(|unit| unit.to_be_bytes())
                    .collect()
            } else {
                text.bytes().collect()
            };
            for value in [
                *platform,
                if *platform == 3 { 1 } else { 0 },
                *language,
                *id,
                bytes.len() as u16,
                strings.len() as u16,
            ] {
                records.extend(value.to_be_bytes());
            }
            strings.extend(bytes);
        }
        let mut table = Vec::new();
        for value in [0u16, names.len() as u16, 6 + records.len() as u16] {
            table.extend(value.to_be_bytes());
        }
        table.extend(records);
        table.extend(strings);

        let mut file = Vec::new();
        file.extend(0x0001_0000u32.to_be_bytes());
        file.extend(2u16.to_be_bytes());
        file.extend([0u8; 6]);
        file.extend(*b"name");
        file.extend(0u32.to_be_bytes());
        file.extend(44u32.to_be_bytes());
        file.extend((table.len() as u32).to_be_bytes());
        file.extend(*b"glyf");
        file.extend([0u8; 12]);
        file.extend(table);
        file
    }

    #[test]
    fn the_family_comes_from_the_name_table() {
        let file = font_with_names(&[
            (3, 0x409, 1, "Segoe UI Semibold"),
            (3, 0x409, 2, "Regular"),
            (3, 0x409, 16, "Segoe UI"),
        ]);
        assert_eq!(font_families(&mut Cursor::new(file)), ["Segoe UI"]);
    }

    #[test]
    fn english_is_preferred_and_macintosh_names_still_work() {
        let file = font_with_names(&[(3, 0x407, 1, "Schrift"), (3, 0x409, 1, "Font")]);
        assert_eq!(font_families(&mut Cursor::new(file)), ["Font"]);
        let file = font_with_names(&[(1, 0, 1, "Chicago")]);
        assert_eq!(font_families(&mut Cursor::new(file)), ["Chicago"]);
    }

    #[test]
    fn bitmap_fonts_are_left_out() {
        let mut file = font_with_names(&[(3, 0x409, 1, "Emoji")]);
        assert_eq!(font_families(&mut Cursor::new(file.clone())), ["Emoji"]);
        file[28..32].copy_from_slice(b"CBDT");
        assert!(font_families(&mut Cursor::new(file)).is_empty());
    }

    #[test]
    fn a_collection_lists_each_font_and_junk_lists_none() {
        let single = font_with_names(&[(3, 0x409, 1, "Alpha")]);
        let other = font_with_names(&[(3, 0x409, 1, "Beta")]);
        let first = 12 + 2 * 4;
        let second = first + single.len();
        let mut collection = Vec::new();
        collection.extend(*b"ttcf");
        collection.extend(0x0001_0000u32.to_be_bytes());
        collection.extend(2u32.to_be_bytes());
        collection.extend((first as u32).to_be_bytes());
        collection.extend((second as u32).to_be_bytes());
        // The tables of each font are addressed from the file start.
        let fix = |font: &[u8], base: usize| {
            let mut font = font.to_vec();
            let offset = u32::from_be_bytes(font[20..24].try_into().unwrap()) + base as u32;
            font[20..24].copy_from_slice(&offset.to_be_bytes());
            font
        };
        collection.extend(fix(&single, first));
        collection.extend(fix(&other, second));
        assert_eq!(
            font_families(&mut Cursor::new(collection)),
            ["Alpha", "Beta"]
        );

        assert!(font_families(&mut Cursor::new(b"not a font".to_vec())).is_empty());
        assert!(font_families(&mut Cursor::new(Vec::new())).is_empty());
    }

    #[test]
    fn folders_are_walked_for_font_files_only() {
        let root = std::env::temp_dir().join(format!("revo-fonts-{}", std::process::id()));
        let nested = root.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(
            nested.join("a.TTF"),
            font_with_names(&[(3, 0x409, 1, "Nested Face")]),
        )
        .unwrap();
        std::fs::write(root.join("notes.txt"), b"x").unwrap();
        let found = scanned_families(&[root.clone()]);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, ["Nested Face"]);
    }
}
