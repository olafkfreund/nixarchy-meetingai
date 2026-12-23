use std::sync::Barrier;

use nixarchy_meetingai::db::Database;

/// The first opens of a process, at the same moment and on different files (#57). SQLite says it is
/// ready before SQLCipher is, and a key set in between is refused. Only the first opens of a process
/// can show it, so this program has no other test.
#[test]
fn first_opens_at_the_same_moment_all_work() {
    let folder = std::env::temp_dir().join(format!("first-open-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&folder).unwrap();
    let start = Barrier::new(16);
    std::thread::scope(|s| {
        for i in 0..16 {
            let (path, start) = (folder.join(format!("{i}.db")), &start);
            s.spawn(move || {
                start.wait();
                Database::open(&path).unwrap();
            });
        }
    });
    std::fs::remove_dir_all(&folder).unwrap();
}
