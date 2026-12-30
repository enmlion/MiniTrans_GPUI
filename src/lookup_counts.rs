use gpui::{App, Div, Task, div, prelude::*, px, rgb};
use rusqlite::{Connection, params};

pub(crate) fn record(headword: &str, cx: &App) -> Task<u32> {
    let headword = headword.trim().to_lowercase();
    cx.background_executor()
        .spawn(async move { increment(&headword).unwrap_or_default() })
}

fn increment(headword: &str) -> Option<u32> {
    if !headword.chars().any(char::is_alphanumeric) {
        return None;
    }
    let root = crate::cache_storage::system_paths().root;
    std::fs::create_dir_all(&root).ok()?;
    let db = Connection::open(root.join("lookup_counts.sqlite")).ok()?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS lookup_counts (
            headword TEXT PRIMARY KEY,
            visits INTEGER NOT NULL
        ) WITHOUT ROWID;",
    )
    .ok()?;
    // Both windows share this file. Increment and read back in one atomic statement.
    db.query_row(
        "INSERT INTO lookup_counts (headword, visits) VALUES (?1, 1)
         ON CONFLICT(headword) DO UPDATE SET visits = min(visits + 1, ?2)
         RETURNING visits",
        params![headword, u32::MAX],
        |row| row.get(0),
    )
    .ok()
}

pub(crate) fn badge(count: u32) -> Div {
    div()
        .min_w(px(0.))
        .truncate()
        .rounded_full()
        .px(px(7.))
        .text_size(px(11.))
        .line_height(px(18.))
        .bg(rgb(0xf2f2f7))
        .text_color(rgb(0x6e6e73))
        .child(format!("第 {count} 次偶遇"))
}
