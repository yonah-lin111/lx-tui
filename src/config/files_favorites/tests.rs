//! 单元测试；仅测试构建编译。
use super::*;

#[test]
fn favorites_roundtrip_saves_and_loads_atomically() {
    let dir = std::env::temp_dir().join(format!("lx-tui-fav-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let path = dir.join("files_favorites.json");
    let items = vec![
        FilesFavoriteRecord {
            scope_key: "local".into(),
            path: "/Users/yonah/projects".into(),
            name: "projects".into(),
            is_dir: true,
        },
        FilesFavoriteRecord {
            scope_key: "remote://windows-box".into(),
            path: "C:\\Users\\Lenovo".into(),
            name: "Lenovo".into(),
            is_dir: true,
        },
    ];
    save_favorites_to(&path, &items).expect("save");
    let loaded = load_favorites_from(&path);
    assert_eq!(loaded.items, items);
    let _ = fs::remove_dir_all(&dir);
}
