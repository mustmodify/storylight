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
        "Untitled".to_string()
    } else {
        trimmed.to_string()
    }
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
}
