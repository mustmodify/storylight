//! The undecodable list of one collection (#259): the folder's photos and the ones in its subfolders, never a
//! sibling folder whose name starts the same way, whatever the case of the path asked for.

use storylight_catalog::Catalog;

#[test]
fn the_list_of_a_folder_has_its_own_files_and_its_subfolders_but_not_a_sibling_with_the_same_start() {
    let d = std::env::temp_dir().join(format!("storylight-decode-under-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let (cat, _) = Catalog::open_at(&d.join("t.slcat"), None, None).unwrap();
    // a failure is recorded only for a photo of a registered collection (#261)
    for c in ["E:/Photos/Shoot", "E:/Photos/Shoot/sub", "E:/Photos/Shoot2", "E:/Photos/Shoo", "E:/Photos/Other"] {
        cat.collection_add(c, "c", "import").unwrap();
    }
    for p in ["E:/Photos/Shoot/a.cr3", "E:/Photos/Shoot/sub/b.cr3", "E:/Photos/Shoot2/c.cr3", "E:/Photos/Shoo/d.cr3", "E:/Photos/Other/e.cr3"] {
        cat.set_decode_error(p, "bad").unwrap();
    }
    let paths = |dir: &str| cat.decode_errors_under(dir).unwrap().into_keys().collect::<Vec<_>>();
    assert_eq!(paths("E:/Photos/Shoot"), vec!["e:/photos/shoot/a.cr3", "e:/photos/shoot/sub/b.cr3"]);
    assert_eq!(paths("e:/photos/shoot/"), vec!["e:/photos/shoot/a.cr3", "e:/photos/shoot/sub/b.cr3"], "case and a closing slash do not matter");
    assert_eq!(paths("E:/Photos/Shoot2"), vec!["e:/photos/shoot2/c.cr3"]);
    assert!(paths("E:/Photos/Nothing").is_empty());
    let _ = std::fs::remove_dir_all(&d);
}
