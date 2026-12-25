//! The tags Windows keeps for a folder: Explorer's "Tags" of a folder are written into its `desktop.ini`, under the section of the
//! summary information property set, as `Prop5=31,Games;Work` (31 is VT_LPWSTR, the tags are separated by semicolons).
//!
//! WHY (issue 655: "in explorer if i group by tags it separates properly in a "Games" section, but in rustyfiles it shows as "No
//! tag"). rustyfiles' Group by Tag knew only its own tags. Pure: the caller reads the file.

/// The section of the property set Windows keeps a folder's tags in.
const SECTION: &str = "[{F29F85E0-4FF9-1068-AB91-08002B27B3D9}]";

/// The tags in a `desktop.ini`'s text, in their order, each once (trimmed, empty ones left out).
pub fn folder_tags(ini: &str) -> Vec<String> {
    let mut inside = false;
    for line in ini.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line.eq_ignore_ascii_case(SECTION);
            continue;
        }
        if !inside {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        if !key.trim().eq_ignore_ascii_case("Prop5") {
            continue;
        }
        // "31,Games;Work": the type, then the text
        let text = value.split_once(',').map_or(value, |(_, t)| t);
        let mut out: Vec<String> = Vec::new();
        for t in text.split(';').map(str::trim).filter(|t| !t.is_empty()) {
            if !out.iter().any(|o| o.eq_ignore_ascii_case(t)) {
                out.push(t.to_string());
            }
        }
        return out;
    }
    Vec::new()
}

/// The same `desktop.ini` text with the folder's Windows tags replaced by `tags` (empty: removed).
/// Every other section and key stays as it was; the section is created at the end when absent and
/// dropped when it is left empty. Tags are trimmed, empties and repeats (any letter case) left out,
/// and a tag may not hold the separators `;` or a newline.
pub fn with_folder_tags(ini: &str, tags: &[String]) -> String {
    let mut clean: Vec<String> = Vec::new();
    for t in tags {
        let t = t.trim().replace([';', '\n', '\r'], " ");
        let t = t.trim().to_string();
        if !t.is_empty() && !clean.iter().any(|o: &String| o.eq_ignore_ascii_case(&t)) {
            clean.push(t);
        }
    }
    let mut out: Vec<String> = Vec::new();
    let mut inside = false;
    let mut section_at: Option<usize> = None;
    for line in ini.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            inside = trimmed.eq_ignore_ascii_case(SECTION);
            if inside {
                section_at = Some(out.len());
            }
            out.push(line.to_string());
            continue;
        }
        if inside {
            if let Some((key, _)) = trimmed.split_once('=')
                && key.trim().eq_ignore_ascii_case("Prop5")
            {
                continue;
            }
        }
        out.push(line.to_string());
    }
    if !clean.is_empty() {
        let entry = format!("Prop5=31,{}", clean.join(";"));
        match section_at {
            Some(i) => out.insert(i + 1, entry),
            None => {
                out.push(SECTION.to_string());
                out.push(entry);
            }
        }
    } else if let Some(i) = section_at {
        // drop the section header when nothing is left under it
        let has_keys = out[i + 1..].iter().take_while(|l| !l.trim().starts_with('[')).any(|l| !l.trim().is_empty());
        if !has_keys {
            out.remove(i);
        }
    }
    let mut text = out.join("\r\n");
    if !text.is_empty() {
        text.push_str("\r\n");
    }
    text
}

/// The note Windows keeps for a folder in its `desktop.ini` (issue 2038). Explorer shows it in the
/// Comment column. It lives in the shell class section under the InfoTip key.
pub fn folder_note(ini: &str) -> Option<String> {
    let mut inside = false;
    for line in ini.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line.eq_ignore_ascii_case("[.ShellClassInfo]");
            continue;
        }
        if !inside {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        if !key.trim().eq_ignore_ascii_case("InfoTip") {
            continue;
        }
        let value = value.trim();
        let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value).trim();
        return (!value.is_empty()).then(|| value.to_string());
    }
    None
}

/// A `desktop.ini`'s bytes as text: Windows writes it in UTF-16 (with its byte order mark) when a name needs it, else in the ANSI
/// code page (read here as UTF-8, which the tags' ASCII letters are).
pub fn ini_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folders_windows_tags_are_read() {
        let ini = "[.ShellClassInfo]\r\nIconResource=x.ico,0\r\n[{F29F85E0-4FF9-1068-AB91-08002B27B3D9}]\r\nProp5=31,Games; Work ;games\r\n";
        assert_eq!(folder_tags(ini), ["Games", "Work"]);
        assert!(folder_tags("[.ShellClassInfo]\nProp5=31,NotHere\n").is_empty(), "only in the property set's section");
        assert!(folder_tags("").is_empty());
    }

    #[test]
    fn a_folders_note_is_read_from_the_shell_class_section() {
        let ini = "[.ShellClassInfo]\r\nIconResource=x.ico,0\r\nInfoTip=Games = fun\r\n[Other]\r\nInfoTip=No\r\n";
        assert_eq!(folder_note(ini).as_deref(), Some("Games = fun"));
        assert_eq!(folder_note("[.ShellClassInfo]\nInfoTip=  \n"), None);
        assert_eq!(folder_note("[Other]\nInfoTip=No\n"), None);
    }

    #[test]
    fn a_folders_windows_tags_are_written_back() {
        let ini = "[.ShellClassInfo]\r\nIconResource=x.ico,0\r\nInfoTip=Hi\r\n";
        let written = with_folder_tags(ini, &["Games".into(), " Work ".into(), "games".into()]);
        assert_eq!(folder_tags(&written), ["Games", "Work"]);
        assert!(written.contains("IconResource=x.ico,0") && written.contains("InfoTip=Hi"), "{written}");
        let replaced = with_folder_tags(&written, &["Solo".into()]);
        assert_eq!(folder_tags(&replaced), ["Solo"]);
        let cleared = with_folder_tags(&replaced, &[]);
        assert!(folder_tags(&cleared).is_empty() && !cleared.contains("Prop5") && !cleared.contains("F29F85E0"), "{cleared}");
        assert!(cleared.contains("InfoTip=Hi"), "{cleared}");
        assert_eq!(with_folder_tags("", &[]), "");
    }

    #[test]
    fn utf16_and_utf8_files_read_the_same() {
        let text = "[{F29F85E0-4FF9-1068-AB91-08002B27B3D9}]\r\nProp5=31,Oyunlar\r\n";
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend(text.encode_utf16().flat_map(|u| u.to_le_bytes()));
        assert_eq!(folder_tags(&ini_text(&utf16)), ["Oyunlar"]);
        assert_eq!(folder_tags(&ini_text(text.as_bytes())), ["Oyunlar"]);
    }
}
