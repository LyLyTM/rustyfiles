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

/// Explorer's rating of a file or folder (`System.Rating`): a number 0-99 shown as stars.
/// The values Explorer writes for 1-5 stars; 0 (or no value) is unrated.
pub fn rating_value(stars: u8) -> Option<u32> {
    match stars {
        1 => Some(1),
        2 => Some(25),
        3 => Some(50),
        4 => Some(75),
        5 => Some(99),
        _ => None,
    }
}

/// The stars a stored rating value shows as (Explorer's bands: 1-12 one star, then a band of 25).
pub fn rating_stars(value: u32) -> u8 {
    match value {
        0 => 0,
        1..=12 => 1,
        13..=37 => 2,
        38..=62 => 3,
        63..=87 => 4,
        _ => 5,
    }
}

/// A rating as Explorer's column shows it: filled and empty stars ("★★★☆☆").
pub fn rating_text(stars: u8) -> String {
    let stars = stars.min(5);
    "★".repeat(stars as usize) + &"☆".repeat(5 - stars as usize)
}

/// The section of the property set Windows keeps a folder's rating in (`System.Rating`, Prop9).
const RATING_SECTION: &str = "[{64440492-4C8B-11D1-8B70-080036B11A03}]";

/// The rating Windows keeps for a folder in its `desktop.ini`, as stars (0: unrated).
/// Written there as `Prop9=19,75` (19 is VT_UI4, 75 the stored value).
pub fn folder_rating(ini: &str) -> u8 {
    let mut inside = false;
    for line in ini.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line.eq_ignore_ascii_case(RATING_SECTION);
            continue;
        }
        if !inside {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        if !key.trim().eq_ignore_ascii_case("Prop9") {
            continue;
        }
        let text = value.split_once(',').map_or(value, |(_, t)| t);
        return text.trim().parse::<u32>().map(rating_stars).unwrap_or(0);
    }
    0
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
    fn ratings_round_trip_through_stars() {
        for stars in 1..=5u8 {
            assert_eq!(rating_stars(rating_value(stars).unwrap()), stars);
        }
        assert_eq!(rating_value(0), None);
        assert_eq!(rating_stars(0), 0);
        assert_eq!(rating_text(3), "★★★☆☆");
        assert_eq!(rating_text(0), "☆☆☆☆☆");
        let ini = "[{64440492-4C8B-11D1-8B70-080036B11A03}]\r\nProp9=19,75\r\n";
        assert_eq!(folder_rating(ini), 4);
        assert_eq!(folder_rating("[.ShellClassInfo]\nProp9=19,99\n"), 0, "only in the rating section");
        assert_eq!(folder_rating(""), 0);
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
