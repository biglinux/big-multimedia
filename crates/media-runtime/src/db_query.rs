//! Reads the library's database on a worker thread.

use big_media_components::player_chrome::spawn_blocking_result;

use big_media_data::db::DbHandle;

/// Run `query` on a worker thread and give its answer to `on_result` on the
/// main thread.
pub fn spawn_db_query<T, Q, U>(db: DbHandle, query: Q, on_result: U)
where
    T: Send + 'static,
    Q: FnOnce(&rusqlite::Connection) -> T + Send + 'static,
    U: FnOnce(T) + 'static,
{
    spawn_blocking_result(
        move || {
            let conn = db.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            query(&conn)
        },
        on_result,
    );
}
