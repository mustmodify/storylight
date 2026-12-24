//! Where the project lives on the web (#1089, #1090): ONE constant. The `_for` functions give `None` for anything that is not `owner/name`, so an empty
//! name would mean no new-issue button and no update request.

/// The public repository, as `owner/name` on GitHub.
pub const REPO: &str = "mustmodify/storylight";

fn when_set(repo: &str, f: impl FnOnce(&str) -> String) -> Option<String> {
    let r = repo.trim().trim_matches('/');
    (!r.is_empty() && r.split('/').count() == 2 && r.split('/').all(|p| !p.is_empty())).then(|| f(r))
}

/// The page that opens a new issue.
pub fn issues_new_url_for(repo: &str) -> Option<String> {
    when_set(repo, |r| format!("https://github.com/{r}/issues/new"))
}

/// The public API address of the repository's latest (non-draft, non-pre-release) release.
pub fn latest_release_api_for(repo: &str) -> Option<String> {
    when_set(repo, |r| format!("https://api.github.com/repos/{r}/releases/latest"))
}

/// The start of every release page address of the repository: a release's `html_url` must begin with it to be believed.
pub fn releases_prefix_for(repo: &str) -> Option<String> {
    when_set(repo, |r| format!("https://github.com/{r}/releases/"))
}

pub fn issues_new_url() -> Option<String> {
    issues_new_url_for(REPO)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_repository_is_the_public_one_and_has_its_three_addresses() {
        assert_eq!(REPO, "mustmodify/storylight", "JW's public repository (12-23)");
        assert_eq!(issues_new_url().as_deref(), Some("https://github.com/mustmodify/storylight/issues/new"));
        assert_eq!(latest_release_api_for(REPO).as_deref(), Some("https://api.github.com/repos/mustmodify/storylight/releases/latest"));
        assert_eq!(releases_prefix_for(REPO).as_deref(), Some("https://github.com/mustmodify/storylight/releases/"));
    }

    #[test]
    fn an_owner_and_name_make_the_three_addresses_and_anything_else_makes_none() {
        assert_eq!(issues_new_url_for("o/n").as_deref(), Some("https://github.com/o/n/issues/new"));
        assert_eq!(latest_release_api_for("/o/n/").as_deref(), Some("https://api.github.com/repos/o/n/releases/latest"));
        assert_eq!(releases_prefix_for("o/n").as_deref(), Some("https://github.com/o/n/releases/"));
        for bad in ["", " ", "o", "o/", "/n", "a/b/c"] {
            assert!(issues_new_url_for(bad).is_none(), "{bad:?}");
        }
    }
}
