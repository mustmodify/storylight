//! Turning a user's event title into a folder name.

/// Make a name safe for a Windows path while keeping it readable.
///
/// A colon in a title ("Concert: Songs from 1985") is the common case, and
/// mapping it straight to `-` yields "Concert- Songs"; turning ": " into " - "
/// reads the way the title does.
pub fn sanitize_folder_name(name: &str) -> String {
    let replaced = name.replace(": ", " - ");
    let mapped: String = replaced
        .chars()
        .map(|c| {
            if "\\/:*?\"<>|".contains(c) || (c as u32) < 0x20 {
                '-'
            } else {
                c
            }
        })
        .collect();
    // Collapse whitespace runs, then trim trailing dots and spaces — Windows
    // silently strips those from directory names, which would make the stored
    // destination path disagree with what is actually on disk.
    let collapsed = mapped.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if trimmed.is_empty() {
        return "Untitled".to_string();
    }
    // Cut on a character boundary (never inside a multi-byte one), and trim again: the cut can leave a dot or a space at the end.
    let cut: String = trimmed.chars().take(MAX_NAME_CHARS).collect();
    let cut = cut.trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    if is_reserved(cut) {
        format!("{cut}_")
    } else {
        cut.to_string()
    }
}

/// Longest folder name made from a title, in characters: a destination is a path of several of them and Windows stops at 260.
const MAX_NAME_CHARS: usize = 200;

/// Whether Windows refuses this as a name: CON, PRN, AUX, NUL, COM1-9 and LPT1-9, in any case, with or without an extension.
fn is_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

#[cfg(test)]
mod tests {
    use super::sanitize_folder_name;

    #[test]
    fn colon_becomes_a_readable_dash() {
        assert_eq!(
            sanitize_folder_name("Asheville Oak Chorus Concert: Songs from 1985"),
            "Asheville Oak Chorus Concert - Songs from 1985"
        );
    }

    #[test]
    fn other_illegal_characters_are_replaced() {
        assert_eq!(sanitize_folder_name("a/b\\c*d?e\"f<g>h|i"), "a-b-c-d-e-f-g-h-i");
    }

    #[test]
    fn trailing_dots_and_spaces_go_away() {
        assert_eq!(sanitize_folder_name("  Sunrise 8/7  ...  "), "Sunrise 8-7");
    }

    #[test]
    fn empty_input_still_yields_a_folder() {
        assert_eq!(sanitize_folder_name("   "), "Untitled");
    }

    /// IMP-28: Windows refuses CON, PRN, AUX, NUL, COM1-9 and LPT1-9 as a name, with or without an extension, in any case.
    #[test]
    fn a_windows_reserved_name_gets_an_underscore() {
        assert_eq!(sanitize_folder_name("CON"), "CON_");
        assert_eq!(sanitize_folder_name("nul"), "nul_");
        assert_eq!(sanitize_folder_name("Com3"), "Com3_");
        assert_eq!(sanitize_folder_name("aux.txt"), "aux.txt_");
        assert_eq!(sanitize_folder_name("LPT9"), "LPT9_");
        for fine in ["Console", "CON 2", "COM10", "Lpt", "Concert"] {
            assert_eq!(sanitize_folder_name(fine), fine);
        }
    }

    /// IMP-28: a very long title is cut on a character boundary (never inside a multi-byte one) and does not end in a dot or space.
    #[test]
    fn a_very_long_name_is_cut_on_a_character_boundary() {
        let long = "é".repeat(500);
        let out = sanitize_folder_name(&long);
        assert_eq!(out.chars().count(), 200);
        assert!(out.chars().all(|c| c == 'é'));
        let spaced = format!("{} . .", "a".repeat(199) + " b");
        let out = sanitize_folder_name(&spaced);
        assert!(out.chars().count() <= 200 && !out.ends_with(' ') && !out.ends_with('.'), "{out:?}");
    }
}
