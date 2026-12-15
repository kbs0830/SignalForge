//! `sqlx::migrate!` 把 `migrations/` 內嵌進執行檔；改了 SQL 檔要重新編譯。

fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
